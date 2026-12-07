use super::StorageConfig;
use super::StorageData;
use super::StorageSlice;
use super::StorageSnapshot;
use super::SyncMode;
use super::pages::{Reader, View};
use super::root::{Meta, Root};
use super::segments::Segments;
use crate::DbError;
use crate::DbErrorType;
use crate::Transaction;
use crate::TransactionMut;
use crate::transaction::ReadView;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

// WHY: lock order (deadlock avoidance): `root`, `snapshots.current`.
pub(crate) struct ConcurrentRoot<S: StorageData> {
    root: RwLock<Root<S>>,

    snapshots: Option<Snapshots>,

    info: Mutex<StorageInfo>,
}

const READERS_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

const IN_PLACE: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StorageInfo {
    pub(crate) name: String,
    pub(crate) len: u64,
    pub(crate) config: StorageConfig,
}

impl StorageInfo {
    fn of<S: StorageData>(storage: &S) -> Self {
        Self {
            name: storage.name().to_string(),
            len: storage.len(),
            config: StorageConfig {
                sync_mode: storage.sync_mode(),
                overlay_limit: storage.overlay_limit(),
                memory_limit: storage.memory_limit(),
            },
        }
    }

    fn refresh<S: StorageData>(&mut self, storage: &S) {
        if self.name != storage.name() {
            storage.name().clone_into(&mut self.name);
        }

        self.len = storage.len();
        self.config = StorageConfig {
            sync_mode: storage.sync_mode(),
            overlay_limit: storage.overlay_limit(),
            memory_limit: storage.memory_limit(),
        };
    }
}

struct Snapshot {
    bytes: StorageSnapshot,
    meta: Result<Arc<Meta>, DbError>,
}

impl Snapshot {
    fn of<S: StorageData>(root: &Root<S>, meta: impl FnOnce(&Meta) -> Arc<Meta>) -> Option<Self> {
        Some(Self {
            bytes: root.storage().snapshot()?,
            meta: root.read().map(|(_, committed)| meta(&committed)),
        })
    }
}

struct Snapshots {
    current: Mutex<Arc<Snapshot>>,

    retired: Mutex<Vec<Arc<Snapshot>>>,

    writing: Arc<Snapshot>,

    spare: Mutex<Option<Arc<Meta>>>,
}

impl Snapshots {
    fn new(snapshot: Snapshot) -> Self {
        Self {
            current: Mutex::new(Arc::new(snapshot)),
            retired: Mutex::new(Vec::new()),
            writing: Arc::new(Snapshot {
                bytes: StorageSnapshot::Segments(Segments::default()),
                meta: Err(DbError::storage(
                    DbErrorType::NotAllowed,
                    "Storage is being written",
                )),
            }),
            spare: Mutex::new(None),
        }
    }

    fn meta(&self, meta: &Meta) -> Arc<Meta> {
        let spare = self
            .spare
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Self::reuse(spare, meta)
    }

    fn reuse(mut spare: Option<Arc<Meta>>, meta: &Meta) -> Arc<Meta> {
        match spare.as_mut().and_then(Arc::get_mut) {
            Some(spare) => spare.copy_detached(meta),
            None => return Arc::new(meta.detached()),
        }

        spare.expect("spare is set")
    }

    fn spare(snapshot: Arc<Snapshot>) -> Option<Arc<Meta>> {
        match Arc::try_unwrap(snapshot) {
            Ok(Snapshot { meta: Ok(meta), .. }) => Some(meta),
            _ => None,
        }
    }

    fn recycle(&self, snapshot: Arc<Snapshot>) {
        if let Some(meta) = Self::spare(snapshot) {
            *self.spare.lock().unwrap_or_else(PoisonError::into_inner) = Some(meta);
        }
    }

    fn current(&self) -> MutexGuard<'_, Arc<Snapshot>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retired(&self) -> MutexGuard<'_, Vec<Arc<Snapshot>>> {
        let mut retired = self.retired.lock().unwrap_or_else(PoisonError::into_inner);

        for snapshot in retired.extract_if(.., |snapshot| Arc::strong_count(snapshot) == 1) {
            self.recycle(snapshot);
        }

        retired
    }

    fn retire(&self, snapshot: Arc<Snapshot>) {
        if Arc::ptr_eq(&snapshot, &self.writing) {
            return;
        }

        let mut retired = self.retired();

        if Arc::strong_count(&snapshot) > 1 {
            retired.push(snapshot);
        } else {
            drop(retired);
            self.recycle(snapshot);
        }
    }

    fn publish_of<S: StorageData>(&self, root: &Root<S>) {
        let mut current = self.current();

        if let Some(snapshot) = Arc::get_mut(&mut current)
            && let Some(bytes) = root.storage().snapshot()
        {
            snapshot.bytes = bytes;

            match root.read() {
                Ok((_, committed)) => match snapshot.meta.as_mut().ok().and_then(Arc::get_mut) {
                    Some(meta) => meta.copy_detached(&committed),
                    None => snapshot.meta = Ok(Arc::new(committed.detached())),
                },
                Err(e) => snapshot.meta = Err(e),
            }

            return;
        }

        drop(current);

        if let Some(snapshot) = Snapshot::of(root, |meta| self.meta(meta)) {
            self.publish(snapshot);
        }
    }

    fn publish(&self, snapshot: Snapshot) {
        let old = std::mem::replace(&mut *self.current(), Arc::new(snapshot));
        self.retire(old);
    }
}

struct WriteGuard<'a, S: StorageData> {
    parent: &'a ConcurrentRoot<S>,
    root: RwLockWriteGuard<'a, Root<S>>,
    published: bool,
}

impl<S: StorageData> Drop for WriteGuard<'_, S> {
    fn drop(&mut self) {
        let parent = self.parent;
        parent
            .info
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refresh(self.root.storage());

        if !self.published
            && let Some(snapshots) = &parent.snapshots
        {
            snapshots.publish_of(&self.root);
        }
    }
}

impl<S: StorageData> ConcurrentRoot<S> {
    pub(crate) fn new(mut root: Root<S>) -> Self {
        let snapshots = Snapshot::of(&root, |meta| Arc::new(meta.detached())).map(|snapshot| {
            root.storage_mut().disable_spill();
            Snapshots::new(snapshot)
        });
        let info = StorageInfo::of(root.storage());

        Self {
            info: Mutex::new(info),
            root: RwLock::new(root),
            snapshots,
        }
    }

    pub(crate) fn transaction<T, E>(
        &self,
        f: impl FnOnce(&Transaction<S>) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<DbError>,
    {
        if let Some(snapshots) = &self.snapshots {
            let mut snapshot = Arc::clone(&snapshots.current());

            if matches!(&snapshot.meta, Err(error) if error.ty == DbErrorType::Poisoned) {
                if let Err(error) = self.heal() {
                    return f(&Transaction::failed(
                        ReadView::Concurrent(SnapshotView(&snapshot.bytes)),
                        error,
                    ));
                }

                snapshot = Arc::clone(&snapshots.current());
            }

            let view = SnapshotView(&snapshot.bytes);

            return match &snapshot.meta {
                Ok(meta) => f(&Transaction::new(
                    ReadView::Concurrent(view),
                    Cow::Borrowed(&**meta),
                )),
                Err(error) => f(&Transaction::failed(
                    ReadView::Concurrent(view),
                    error.clone(),
                )),
            };
        }

        let mut root = self.read_root();

        if root.poisoned() {
            drop(root);
            let healed = self.heal();
            root = self.read_root();

            if let Err(error) = healed {
                return f(&Transaction::failed(
                    ReadView::Committed(Reader::new(root.storage())),
                    error,
                ));
            }
        }

        let base = Reader::new(root.storage());

        match root.read() {
            Ok((reader, meta)) => f(&Transaction::new(
                ReadView::Committed(reader),
                Cow::Borrowed(&*meta),
            )),
            Err(error) => f(&Transaction::failed(ReadView::Committed(base), error)),
        }
    }

    /// Run a mutable (write) transaction.
    pub(crate) fn transaction_mut<T, E: From<DbError>>(
        &self,
        f: impl FnOnce(&mut TransactionMut<S>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut guard = self.lock_write();
        let root_mut = guard.root.begin().map_err(E::from)?;
        let mut transaction = TransactionMut::new(root_mut);
        let result = match f(&mut transaction) {
            Ok(result) => result,
            Err(error) => return Err(transaction.rollback().map_or_else(E::from, |()| error)),
        };
        let in_place = self.write_in_place(&transaction);
        let committed = transaction.commit();
        self.publish_in_place(in_place, &mut guard);
        committed.map_err(E::from)?;
        Ok(result)
    }

    fn write_in_place(&self, transaction: &TransactionMut<'_, S>) -> Option<InPlace<'_>> {
        let snapshots = self.snapshots.as_ref()?;
        let mut current = snapshots.current();

        if Arc::strong_count(&current) == 1
            && let Some((written, SyncMode::None)) = transaction.written()
            && written <= IN_PLACE
            && match &current.bytes {
                StorageSnapshot::Segments(bytes) => bytes.holders() == 2,
                StorageSnapshot::File(file) => file.stop_recording_if_sole(),
            }
        {
            let spare = Snapshots::spare(std::mem::replace(
                &mut *current,
                Arc::clone(&snapshots.writing),
            ));
            return Some(InPlace { current, spare });
        }

        None
    }

    fn publish_in_place(&self, in_place: Option<InPlace<'_>>, guard: &mut WriteGuard<'_, S>) {
        let (
            Some(InPlace {
                mut current,
                mut spare,
            }),
            Some(snapshots),
        ) = (in_place, &self.snapshots)
        else {
            return;
        };

        if let Some(snapshot) =
            Snapshot::of(&guard.root, |meta| Snapshots::reuse(spare.take(), meta))
        {
            *current = Arc::new(snapshot);
            guard.published = true;
        }

        drop(current);

        if let Some(meta) = spare {
            *snapshots
                .spare
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(meta);
        }

        drop(snapshots.retired());
    }

    pub(crate) fn info(&self) -> StorageInfo {
        self.info
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn with_storage<T>(&self, f: impl FnOnce(&S) -> T) -> T {
        let root = self.read_root();
        f(root.storage())
    }

    pub(crate) fn with_storage_mut<T>(&self, f: impl FnOnce(&mut S) -> T) -> T {
        let mut guard = self.lock_write();
        let result = f(guard.root.storage_mut());

        if self.snapshots.is_some() {
            guard.root.storage_mut().disable_spill();
        }

        result
    }

    pub(crate) fn with_root_mut<T, E: From<DbError>>(
        &self,
        f: impl FnOnce(&mut Root<S>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut guard = self.lock_write();
        let current = self.exclude_file_readers();
        let result = f(&mut guard.root);
        self.republish(&mut guard, current);
        result
    }

    /// Atomically replaces the internal [`Root`] (and its storage) with
    pub(crate) fn restore(&self, mut new_root: Root<S>) -> Result<(), DbError> {
        let mut guard = self.lock_write();

        if new_root.page_shift() != guard.root.page_shift() {
            return Err(DbError::storage(
                DbErrorType::NotAllowed,
                "restore: page shift mismatch".to_string(),
            ));
        }

        if self.snapshots.is_some() {
            new_root.storage_mut().disable_spill();
        }

        let current = self.exclude_file_readers();
        *guard.root = new_root;
        self.republish(&mut guard, current);
        Ok(())
    }

    fn exclude_file_readers(&self) -> Option<MutexGuard<'_, Arc<Snapshot>>> {
        let snapshots = self.snapshots.as_ref()?;
        let mut current = snapshots.current();

        if !matches!(current.bytes, StorageSnapshot::File(_)) {
            return None;
        }

        let start = std::time::Instant::now();
        let mut waited = 0_u32;

        while (Arc::strong_count(&current) > 1 || !snapshots.retired().is_empty())
            && start.elapsed() < READERS_WAIT
        {
            waited += 1;

            if waited < 64 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_micros(100));
            }
        }

        let old = std::mem::replace(&mut *current, Arc::clone(&snapshots.writing));
        snapshots.retire(old);
        Some(current)
    }

    fn republish(
        &self,
        guard: &mut WriteGuard<'_, S>,
        current: Option<MutexGuard<'_, Arc<Snapshot>>>,
    ) {
        if let Some(mut current) = current
            && let Some(snapshot) = Snapshot::of(&guard.root, |meta| Arc::new(meta.detached()))
        {
            *current = Arc::new(snapshot);
            guard.published = true;
        }
    }

    #[cfg(test)]
    pub(crate) fn poisoned(&self) -> bool {
        self.read_root().poisoned()
    }

    /// Restores the storage that failed to restore after a transaction.
    fn heal(&self) -> Result<(), DbError> {
        self.lock_write().root.begin().map(drop)
    }

    fn lock_write(&self) -> WriteGuard<'_, S> {
        WriteGuard {
            parent: self,
            root: self.root.write().unwrap_or_else(|poisoned| {
                self.root.clear_poison();
                poisoned.into_inner()
            }),
            published: false,
        }
    }

    fn read_root(&self) -> RwLockReadGuard<'_, Root<S>> {
        self.root.read().unwrap_or_else(PoisonError::into_inner)
    }
}

struct InPlace<'a> {
    current: MutexGuard<'a, Arc<Snapshot>>,
    spare: Option<Arc<Meta>>,
}

pub(crate) struct SnapshotView<'a>(&'a StorageSnapshot);

impl View for SnapshotView<'_> {
    fn len(&self) -> u64 {
        match self.0 {
            StorageSnapshot::Segments(bytes) => bytes.len(),
            StorageSnapshot::File(file) => file.len(),
        }
    }

    fn read(&self, pos: u64, len: u64) -> Result<StorageSlice<'_>, DbError> {
        let end = pos.saturating_add(len);

        if end > self.len() {
            return Err(DbError::storage(
                DbErrorType::OutOfBounds,
                format!(
                    "Snapshot read ({pos}..{end}) out of bounds ({})",
                    self.len()
                ),
            ));
        }

        match self.0 {
            StorageSnapshot::Segments(bytes) => Ok(bytes.read(pos, len)),
            StorageSnapshot::File(file) => Ok(StorageSlice::Owned(file.read(pos, len)?)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pages::ViewMut;
    use super::*;
    use crate::DbErrorCategory;
    use crate::QueryBuilder;
    use crate::QueryResult;
    use crate::storage::any_storage::AnyStorageImpl;
    use crate::storage::file_storage::FileStorageImpl;
    use crate::storage::file_storage_memory_mapped::FileStorageMemoryMappedImpl;
    use crate::storage::memory_storage::MemoryStorageImpl;
    use crate::storage::root::Layout;
    use agplatform::Fs;
    use agplatform::Platform;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;
    use std::sync::atomic::Ordering;

    const NAME: &str = "/db";
    const WAL: &str = "/.db";

    type TestRoot = ConcurrentRoot<Toggle>;

    /// A storage of any kind whose snapshots can be switched off, which no
    /// storage of the crate does after providing one.
    struct Toggle {
        inner: AnyStorageImpl<TestPlatform>,
        snapshots: bool,
    }

    impl StorageData for Toggle {
        fn backup(&self, name: &str) -> Result<(), DbError> {
            self.inner.backup(name)
        }

        fn copy(&self, name: &str) -> Result<Self, DbError> {
            self.inner.copy(name).map(|inner| Self {
                inner,
                snapshots: self.snapshots,
            })
        }

        fn flush(&mut self) -> Result<(), DbError> {
            self.inner.flush()
        }

        fn len(&self) -> u64 {
            self.inner.len()
        }

        fn name(&self) -> &str {
            self.inner.name()
        }

        fn new(name: &str) -> Result<Self, DbError> {
            AnyStorageImpl::new(name).map(|inner| Self {
                inner,
                snapshots: true,
            })
        }

        fn read(&self, pos: u64, value_len: u64) -> Result<StorageSlice<'_>, DbError> {
            self.inner.read(pos, value_len)
        }

        fn rename(&mut self, new_name: &str) -> Result<(), DbError> {
            self.inner.rename(new_name)
        }

        fn resize(&mut self, new_len: u64) -> Result<(), DbError> {
            self.inner.resize(new_len)
        }

        fn write(&mut self, pos: u64, bytes: &[u8]) -> Result<(), DbError> {
            self.inner.write(pos, bytes)
        }

        fn set_overlay_limit(&mut self, limit: u64) {
            self.inner.set_overlay_limit(limit);
        }

        fn overlay_limit(&self) -> u64 {
            self.inner.overlay_limit()
        }

        fn set_sync_mode(&mut self, mode: SyncMode) {
            self.inner.set_sync_mode(mode);
        }

        fn sync_mode(&self) -> SyncMode {
            self.inner.sync_mode()
        }

        fn set_memory_limit(&mut self, limit: Option<u64>) {
            self.inner.set_memory_limit(limit);
        }

        fn memory_limit(&self) -> Option<u64> {
            self.inner.memory_limit()
        }

        fn snapshot(&self) -> Option<StorageSnapshot> {
            if self.snapshots {
                self.inner.snapshot()
            } else {
                None
            }
        }

        fn disable_spill(&mut self) {
            self.inner.disable_spill();
        }

        fn recover_from_wal(&mut self) -> Result<(), DbError> {
            self.inner.recover_from_wal()
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Memory,
        Mapped,
        File,
    }

    const KINDS: [Kind; 3] = [Kind::Memory, Kind::Mapped, Kind::File];

    fn toggle(kind: Kind, platform: &Arc<TestPlatform>, snapshots: bool) -> Toggle {
        let inner = match kind {
            Kind::Memory => AnyStorageImpl::Memory(
                MemoryStorageImpl::with_platform(platform.clone(), NAME).unwrap(),
            ),
            Kind::Mapped => AnyStorageImpl::MemoryMapped(
                FileStorageMemoryMappedImpl::with_platform(platform.clone(), NAME).unwrap(),
            ),
            Kind::File => AnyStorageImpl::File(
                FileStorageImpl::with_platform(platform.clone(), NAME).unwrap(),
            ),
        };

        Toggle { inner, snapshots }
    }

    fn open(kind: Kind, snapshots: bool) -> (TestRoot, Arc<TestPlatform>) {
        let platform = Arc::new(test_platform());
        let storage = toggle(kind, &platform, snapshots);
        let root = Root::open(storage, Layout::default()).unwrap();

        (ConcurrentRoot::new(root), platform)
    }

    fn err(message: &str) -> DbError {
        DbError::db(DbErrorType::NotAllowed, message)
    }

    fn raw_insert(root: &mut Root<Toggle>, count: u64) {
        let mut transaction = TransactionMut::new(root.begin().unwrap());
        transaction
            .exec_mut(QueryBuilder::insert().nodes().count(count).query())
            .unwrap();
        transaction.commit().unwrap();
    }

    /// Inserts nodes, failing the closure afterwards if asked. Every
    /// test of the write transaction uses it to share one instantiation.
    fn run(root: &TestRoot, count: u64, fail: bool) -> Result<QueryResult, DbError> {
        root.transaction_mut(|t| {
            t.exec_mut(QueryBuilder::insert().nodes().count(count).query())
                .and_then(|result| {
                    if fail {
                        Err(err("closure failed"))
                    } else {
                        Ok(result)
                    }
                })
        })
    }

    fn insert(root: &TestRoot, count: u64) -> Result<QueryResult, DbError> {
        run(root, count, false)
    }

    /// Reads the node count, shared by all the tests of the read transaction.
    fn try_nodes(root: &TestRoot) -> Result<u64, DbError> {
        root.transaction(|t| t.exec(QueryBuilder::select().node_count().query()))
            .map(|result| result.result)
    }

    fn nodes(root: &TestRoot) -> u64 {
        try_nodes(root).unwrap()
    }

    /// Shares one closure between the storages with and without snapshots.
    fn limit_after_setting(root: &TestRoot) -> u64 {
        root.with_storage_mut(|storage| {
            storage.set_overlay_limit(5);
            storage.overlay_limit()
        })
    }

    fn detach(meta: &Meta) -> Arc<Meta> {
        Arc::new(meta.detached())
    }

    fn held(root: &TestRoot) -> Option<Segments> {
        match &snapshots(root).current().bytes {
            StorageSnapshot::Segments(bytes) => Some(bytes.clone()),
            StorageSnapshot::File(_) => None,
        }
    }

    fn snapshots(root: &TestRoot) -> &Snapshots {
        root.snapshots.as_ref().unwrap()
    }

    fn meta_of(root: &TestRoot) -> Meta {
        root.with_root_mut(|root| Ok::<_, DbError>(root.read().unwrap().1.into_owned()))
            .unwrap()
    }

    /// Fails to restore the storage of the root after a spilled write.
    fn poison(root: &TestRoot, platform: &Arc<TestPlatform>) {
        root.with_root_mut(|root| {
            root.storage_mut().set_overlay_limit(0);
            let mut transaction = root.begin().unwrap();
            transaction.view.write(1000, &[9; 100]).unwrap();
            platform
                .fs()
                .set_io_error(FsOp::Read, WAL, ErrorKind::Other);
            drop(transaction);
            platform.fs().clear_faults();
            Ok::<_, DbError>(())
        })
        .unwrap();
    }

    fn snapshot_of(root: &TestRoot) -> Snapshot {
        let guard = root.root.read().unwrap();
        Snapshot::of(&guard, detach).unwrap()
    }

    mod storage_info {
        use super::*;

        mod of {
            use super::*;

            #[test]
            fn of_should_describe_name_len_and_config() {
                let platform = Arc::new(test_platform());
                let mut storage = toggle(Kind::File, &platform, true);
                storage.write(0, &[1, 2, 3]).unwrap();
                storage.set_overlay_limit(77);
                storage.set_sync_mode(SyncMode::Commit);
                storage.set_memory_limit(Some(1 << 20));

                let info = StorageInfo::of(&storage);

                assert_eq!(
                    info,
                    StorageInfo {
                        name: NAME.to_string(),
                        len: 3,
                        config: StorageConfig {
                            sync_mode: SyncMode::Commit,
                            overlay_limit: 77,
                            memory_limit: Some(1 << 20),
                        },
                    }
                );
            }
        }

        mod refresh {
            use super::*;

            #[test]
            fn refresh_should_follow_storage() {
                let platform = Arc::new(test_platform());
                let mut storage = toggle(Kind::File, &platform, true);
                let mut info = StorageInfo::of(&storage);
                storage.write(0, &[1, 2, 3]).unwrap();
                storage.rename("/renamed").unwrap();
                storage.set_sync_mode(SyncMode::Strict);

                info.refresh(&storage);

                assert_eq!(info, StorageInfo::of(&storage));
                assert_eq!(info.name, "/renamed");
                assert_eq!(info.len, 3);
            }

            #[test]
            fn refresh_same_name_should_keep_name_allocation() {
                let platform = Arc::new(test_platform());
                let storage = toggle(Kind::Memory, &platform, true);
                let mut info = StorageInfo::of(&storage);
                let pointer = info.name.as_ptr();

                info.refresh(&storage);

                assert_eq!(info.name.as_ptr(), pointer);
            }
        }
    }

    mod snapshot {
        use super::*;

        mod of {
            use super::*;

            #[test]
            fn of_should_take_bytes_and_meta_of_committed_root() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    insert(&root, 3).unwrap();

                    let snapshot = snapshot_of(&root);

                    assert_eq!(snapshot.meta.unwrap().graph.node_count(), 3, "{kind:?}");
                }
            }

            #[test]
            fn of_without_snapshots_should_be_none() {
                let (root, _) = open(Kind::Memory, true);
                root.with_storage_mut(|storage| storage.snapshots = false);
                let guard = root.root.read().unwrap();

                assert!(Snapshot::of(&guard, detach).is_none());
            }

            #[test]
            fn of_poisoned_root_should_hold_error() {
                let (root, platform) = open(Kind::File, true);
                poison(&root, &platform);

                let snapshot = snapshot_of(&root);

                assert_eq!(
                    snapshot.meta.unwrap_err().description,
                    "Storage was not restored after a failed transaction"
                );
            }
        }
    }

    mod snapshots {
        use super::*;

        fn meta(nodes: u64) -> Arc<Meta> {
            let (root, _) = open(Kind::Memory, true);
            insert(&root, nodes).unwrap();

            Arc::new(meta_of(&root).detached())
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_publish_snapshot_and_keep_writing_placeholder_failed() {
                let (root, _) = open(Kind::Memory, true);
                let snapshot = snapshot_of(&root);

                let snapshots = Snapshots::new(snapshot);

                assert!(snapshots.current().meta.is_ok());
                assert_eq!(
                    snapshots.writing.meta.as_ref().unwrap_err(),
                    &DbError::storage(DbErrorType::NotAllowed, "Storage is being written")
                );
                assert!(snapshots.retired.lock().unwrap().is_empty());
                assert!(snapshots.spare.lock().unwrap().is_none());
            }
        }

        mod meta {
            use super::*;

            #[test]
            fn meta_should_reuse_spare_once() {
                let (root, _) = open(Kind::Memory, true);
                insert(&root, 2).unwrap();
                let spare = Arc::new(Meta::default());
                let pointer = Arc::as_ptr(&spare);
                *snapshots(&root).spare.lock().unwrap() = Some(spare);
                let committed = meta_of(&root);

                let first = snapshots(&root).meta(&committed);
                let second = snapshots(&root).meta(&committed);

                assert_eq!(Arc::as_ptr(&first), pointer);
                assert_ne!(Arc::as_ptr(&second), pointer);
                assert_eq!(first.graph.node_count(), 2);
                assert_eq!(second.graph.node_count(), 2);
            }

            #[test]
            fn meta_with_poisoned_spare_lock_should_still_work() {
                let (root, _) = open(Kind::Memory, true);
                let committed = meta_of(&root);
                let snapshots = snapshots(&root);
                let _ = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let _guard = snapshots.spare.lock().unwrap();
                            panic!("poison");
                        })
                        .join()
                });

                assert_eq!(snapshots.meta(&committed).graph.node_count(), 0);
            }
        }

        mod reuse {
            use super::*;

            #[test]
            fn reuse_without_spare_should_allocate() {
                let source = meta(2);

                let reused = Snapshots::reuse(None, &source);

                assert_eq!(reused.graph.node_count(), 2);
                assert!(!Arc::ptr_eq(&reused, &source));
            }

            #[test]
            fn reuse_unique_spare_should_overwrite_it() {
                let source = meta(2);
                let spare = Arc::new(Meta::default());
                let pointer = Arc::as_ptr(&spare);

                let reused = Snapshots::reuse(Some(spare), &source);

                assert_eq!(Arc::as_ptr(&reused), pointer);
                assert_eq!(reused.graph.node_count(), 2);
            }

            #[test]
            fn reuse_shared_spare_should_leave_it_and_allocate() {
                let source = meta(2);
                let spare = Arc::new(Meta::default());
                let other = Arc::clone(&spare);

                let reused = Snapshots::reuse(Some(spare), &source);

                assert!(!Arc::ptr_eq(&reused, &other));
                assert_eq!(other.graph.node_count(), 0);
                assert_eq!(reused.graph.node_count(), 2);
            }
        }

        mod spare {
            use super::*;

            fn snapshot(meta: Result<Arc<Meta>, DbError>) -> Arc<Snapshot> {
                Arc::new(Snapshot {
                    bytes: StorageSnapshot::Segments(Segments::default()),
                    meta,
                })
            }

            #[test]
            fn spare_unique_snapshot_should_give_meta() {
                let meta = meta(1);
                let pointer = Arc::as_ptr(&meta);

                let spare = Snapshots::spare(snapshot(Ok(meta)));

                assert_eq!(spare.map(|meta| Arc::as_ptr(&meta)), Some(pointer));
            }

            #[test]
            fn spare_shared_snapshot_should_give_nothing() {
                let snapshot = snapshot(Ok(meta(1)));
                let _other = Arc::clone(&snapshot);

                assert!(Snapshots::spare(snapshot).is_none());
            }

            #[test]
            fn spare_failed_snapshot_should_give_nothing() {
                let snapshot = snapshot(Err(err("failed")));

                assert!(Snapshots::spare(snapshot).is_none());
            }
        }

        mod recycle {
            use super::*;

            #[test]
            fn recycle_unique_snapshot_should_keep_its_meta_as_spare() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let snapshot = Arc::new(snapshot_of(&root));

                snapshots.recycle(snapshot);

                assert!(snapshots.spare.lock().unwrap().is_some());
            }

            #[test]
            fn recycle_shared_snapshot_should_keep_nothing() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let snapshot = Arc::new(snapshot_of(&root));
                let _other = Arc::clone(&snapshot);

                snapshots.recycle(snapshot);

                assert!(snapshots.spare.lock().unwrap().is_none());
            }
        }

        mod current {
            use super::*;

            #[test]
            fn current_with_poisoned_lock_should_still_lock() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let _ = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let _guard = snapshots.current.lock().unwrap();
                            panic!("poison");
                        })
                        .join()
                });

                assert!(snapshots.current().meta.is_ok());
            }
        }

        mod retired {
            use super::*;

            #[test]
            fn retired_should_recycle_snapshots_no_reader_holds() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let held = Arc::new(snapshot_of(&root));
                let free = Arc::new(snapshot_of(&root));
                snapshots
                    .retired
                    .lock()
                    .unwrap()
                    .extend([Arc::clone(&held), free]);

                let retired = snapshots.retired();

                assert_eq!(retired.len(), 1);
                assert!(Arc::ptr_eq(&retired[0], &held));
                drop(retired);
                assert!(snapshots.spare.lock().unwrap().is_some());
            }

            #[test]
            fn retired_with_poisoned_lock_should_still_lock() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let _ = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let _guard = snapshots.retired.lock().unwrap();
                            panic!("poison");
                        })
                        .join()
                });

                assert!(snapshots.retired().is_empty());
            }
        }

        mod retire {
            use super::*;

            #[test]
            fn retire_writing_placeholder_should_do_nothing() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);

                snapshots.retire(Arc::clone(&snapshots.writing));

                assert!(snapshots.retired.lock().unwrap().is_empty());
                assert!(snapshots.spare.lock().unwrap().is_none());
            }

            #[test]
            fn retire_snapshot_with_reader_should_keep_it_until_released() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let snapshot = Arc::new(snapshot_of(&root));
                let reader = Arc::clone(&snapshot);

                snapshots.retire(snapshot);

                assert_eq!(snapshots.retired.lock().unwrap().len(), 1);
                assert!(snapshots.spare.lock().unwrap().is_none());
                drop(reader);
                assert!(snapshots.retired().is_empty());
                assert!(snapshots.spare.lock().unwrap().is_some());
            }

            #[test]
            fn retire_unreferenced_snapshot_should_recycle_it() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);

                snapshots.retire(Arc::new(snapshot_of(&root)));

                assert!(snapshots.retired.lock().unwrap().is_empty());
                assert!(snapshots.spare.lock().unwrap().is_some());
            }
        }

        mod publish_of {
            use super::*;

            #[test]
            fn publish_of_unshared_snapshot_should_update_it_in_place() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    let before = Arc::as_ptr(&snapshots(&root).current());
                    root.with_storage_mut(|_| ());

                    let mut guard = root.lock_write();
                    guard.root.begin().unwrap().commit().unwrap();
                    snapshots(&root).publish_of(&guard.root);
                    guard.published = true;
                    drop(guard);

                    assert_eq!(Arc::as_ptr(&snapshots(&root).current()), before, "{kind:?}");
                }
            }

            #[test]
            fn publish_of_changed_meta_should_reuse_unshared_meta() {
                let (root, _) = open(Kind::Memory, true);
                let before = Arc::as_ptr(snapshots(&root).current().meta.as_ref().unwrap());

                insert(&root, 3).unwrap();

                let current = snapshots(&root).current();
                assert_eq!(Arc::as_ptr(current.meta.as_ref().unwrap()), before);
                assert_eq!(current.meta.as_ref().unwrap().graph.node_count(), 3);
            }

            #[test]
            fn publish_of_shared_meta_should_allocate_new_one() {
                let (root, _) = open(Kind::Memory, true);
                let held = Arc::clone(snapshots(&root).current().meta.as_ref().unwrap());
                {
                    let mut guard = root.lock_write();
                    raw_insert(&mut guard.root, 1);
                    snapshots(&root).publish_of(&guard.root);
                    guard.published = true;
                }

                let current = snapshots(&root).current();
                assert!(!Arc::ptr_eq(current.meta.as_ref().unwrap(), &held));
                assert_eq!(held.graph.node_count(), 0);
                assert_eq!(current.meta.as_ref().unwrap().graph.node_count(), 1);
            }

            #[test]
            fn publish_of_failed_root_should_hold_error() {
                let (root, platform) = open(Kind::File, true);

                poison(&root, &platform);

                assert!(snapshots(&root).current().meta.is_err());
            }

            #[test]
            fn publish_of_after_failed_snapshot_should_recover_meta() {
                let (root, platform) = open(Kind::File, true);
                poison(&root, &platform);
                assert!(snapshots(&root).current().meta.is_err());

                insert(&root, 1).unwrap();

                assert_eq!(nodes(&root), 1);
                assert!(snapshots(&root).current().meta.is_ok());
            }

            #[test]
            fn publish_of_shared_snapshot_should_publish_new_one_and_retire_old() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    let reader = Arc::clone(&snapshots(&root).current());

                    insert(&root, 2).unwrap();

                    assert_eq!(reader.meta.as_ref().unwrap().graph.node_count(), 0);
                    assert_eq!(nodes(&root), 2, "{kind:?}");
                    assert_eq!(snapshots(&root).retired.lock().unwrap().len(), 1);
                    drop(reader);
                    assert!(snapshots(&root).retired().is_empty());
                }
            }

            #[test]
            fn publish_of_without_storage_snapshot_should_keep_published_one() {
                let (root, _) = open(Kind::Memory, true);
                root.with_storage_mut(|storage| storage.snapshots = false);
                let reader = Arc::clone(&snapshots(&root).current());

                insert(&root, 2).unwrap();

                assert_eq!(nodes(&root), 0);
                assert!(Arc::ptr_eq(&snapshots(&root).current(), &reader));
            }

            #[test]
            fn publish_of_unshared_without_storage_snapshot_should_keep_published_one() {
                let (root, _) = open(Kind::Memory, true);
                root.with_storage_mut(|storage| storage.snapshots = false);

                root.with_storage_mut(|_| ());
                let mut guard = root.lock_write();
                snapshots(&root).publish_of(&guard.root);
                guard.published = true;
                drop(guard);

                assert_eq!(nodes(&root), 0);
            }
        }

        mod publish {
            use super::*;

            #[test]
            fn publish_should_replace_current_and_retire_old() {
                let (root, _) = open(Kind::Memory, true);
                let snapshots = snapshots(&root);
                let old = Arc::clone(&snapshots.current());
                let new = snapshot_of(&root);

                snapshots.publish(new);

                assert!(!Arc::ptr_eq(&snapshots.current(), &old));
                assert_eq!(snapshots.retired.lock().unwrap().len(), 1);
                drop(old);
                assert!(snapshots.retired().is_empty());
            }
        }
    }

    mod write_guard {
        use super::*;

        mod drop {
            use super::*;

            #[test]
            fn drop_should_refresh_info() {
                let (root, _) = open(Kind::File, true);

                {
                    let mut guard = root.lock_write();
                    guard.root.storage_mut().rename("/renamed").unwrap();
                    guard.root.storage_mut().set_sync_mode(SyncMode::Commit);
                    guard.published = true;
                }

                let info = root.info();
                assert_eq!(info.name, "/renamed");
                assert_eq!(info.config.sync_mode, SyncMode::Commit);
            }

            #[test]
            fn drop_unpublished_should_publish_snapshot() {
                let (root, _) = open(Kind::Memory, true);

                {
                    let mut guard = root.lock_write();
                    raw_insert(&mut guard.root, 1);
                }

                assert_eq!(nodes(&root), 1);
            }

            #[test]
            fn drop_published_should_keep_snapshot() {
                let (root, _) = open(Kind::Memory, true);
                let before = Arc::as_ptr(&snapshots(&root).current());

                {
                    let mut guard = root.lock_write();
                    guard.published = true;
                }

                assert_eq!(Arc::as_ptr(&snapshots(&root).current()), before);
            }

            #[test]
            fn drop_without_snapshots_should_only_refresh_info() {
                let (root, _) = open(Kind::Memory, false);

                {
                    let mut guard = root.lock_write();
                    guard.root.storage_mut().rename("/renamed").unwrap();
                }

                assert_eq!(root.info().name, "/renamed");
                assert!(root.snapshots.is_none());
            }

            #[test]
            fn drop_after_panic_in_transaction_should_unlock_root_for_next_writer() {
                for kind in KINDS {
                    for with_snapshots in [true, false] {
                        let (root, _) = open(kind, with_snapshots);
                        insert(&root, 2).unwrap();

                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            root.transaction_mut(|t| -> Result<(), DbError> {
                                t.exec_mut(QueryBuilder::insert().nodes().count(3).query())
                                    .unwrap();
                                panic!("boom")
                            })
                        }));

                        assert!(result.is_err());
                        assert_eq!(nodes(&root), 2, "{kind:?}");
                        assert_eq!(root.with_storage(|s| s.len()), root.info().len);
                        insert(&root, 1).unwrap();
                        assert_eq!(nodes(&root), 3, "{kind:?}");
                        assert!(!root.root.is_poisoned(), "{kind:?}");
                    }
                }
            }
        }
    }

    mod concurrent_root {
        use super::*;

        #[test]
        fn concurrent_root_should_commit_and_read_on_each_storage() {
            for kind in KINDS {
                for with_snapshots in [true, false] {
                    let (root, _) = open(kind, with_snapshots);

                    insert(&root, 3).unwrap();
                    insert(&root, 2).unwrap();

                    assert_eq!(nodes(&root), 5, "{kind:?}, snapshots: {with_snapshots}");
                }
            }
        }

        #[test]
        fn concurrent_root_should_roll_back_on_closure_error_on_each_storage() {
            for kind in KINDS {
                for with_snapshots in [true, false] {
                    let (root, _) = open(kind, with_snapshots);
                    insert(&root, 1).unwrap();

                    let result = run(&root, 4, true);

                    assert_eq!(result.unwrap_err(), err("closure failed"));
                    assert_eq!(nodes(&root), 1, "{kind:?}, snapshots: {with_snapshots}");
                }
            }
        }

        #[test]
        fn concurrent_root_should_roll_back_failed_query_and_keep_working() {
            for kind in KINDS {
                let (root, _) = open(kind, true);
                insert(&root, 1).unwrap();

                let result = root.transaction_mut(|t| {
                    let first = t.exec_mut(QueryBuilder::insert().nodes().count(2).query());
                    let second = t.exec_mut(QueryBuilder::insert().edges().from(98).to(99).query());
                    first.and(second)
                });

                assert!(result.is_err(), "{kind:?}");
                assert_eq!(nodes(&root), 1, "{kind:?}");
                insert(&root, 1).unwrap();
                assert_eq!(nodes(&root), 2, "{kind:?}");
            }
        }

        #[test]
        fn concurrent_root_should_round_trip_values_around_page_and_segment_boundaries_after_reopen()
         {
            for kind in KINDS {
                let sizes = [
                    0_usize, 1, 1023, 1024, 1025, 4095, 4096, 4097, 65535, 65536, 65537, 300_000,
                ];
                let (root, platform) = open(kind, true);

                let mut ids = Vec::new();
                for size in sizes {
                    let value = vec![(size % 251) as u8 + 1; size];
                    let result = root
                        .transaction_mut(|t| {
                            t.exec_mut(
                                QueryBuilder::insert()
                                    .nodes()
                                    .values([[("v", value).into()]])
                                    .query(),
                            )
                        })
                        .unwrap();
                    ids.push(result.elements[0].id);
                }
                let root = if matches!(kind, Kind::Memory) {
                    root
                } else {
                    drop(root);
                    let storage = toggle(kind, &platform, true);
                    ConcurrentRoot::new(Root::open(storage, Layout::default()).unwrap())
                };

                assert_eq!(nodes(&root), sizes.len() as u64, "{kind:?}");
                for (id, size) in ids.into_iter().zip(sizes) {
                    let element = root
                        .transaction(|t| t.exec(QueryBuilder::select().values("v").ids(id).query()))
                        .unwrap();
                    let bytes = element.elements[0].values[0].value.bytes().unwrap();
                    assert_eq!(bytes.len(), size, "{kind:?}, {size}");
                    assert!(
                        bytes.iter().all(|b| *b == (size % 251) as u8 + 1),
                        "{kind:?}, {size}"
                    );
                }
            }
        }

        #[test]
        fn concurrent_root_reader_should_keep_its_snapshot_during_commits() {
            for kind in KINDS {
                let (root, _) = open(kind, true);
                insert(&root, 1).unwrap();

                let seen = root
                    .transaction(|t| {
                        let before = t.node_count();
                        insert(&root, 2).unwrap();
                        insert(&root, 3).unwrap();
                        Ok::<_, DbError>((before, t.node_count()))
                    })
                    .unwrap();

                assert_eq!(seen, (1, 1), "{kind:?}");
                assert_eq!(nodes(&root), 6, "{kind:?}");
            }
        }

        #[test]
        fn concurrent_root_snapshot_readers_should_run_during_write_transaction() {
            for kind in KINDS {
                let (root, _) = open(kind, true);
                insert(&root, 1).unwrap();

                let seen = root
                    .transaction_mut(|t| {
                        t.exec_mut(QueryBuilder::insert().nodes().count(5).query())
                            .unwrap();
                        Ok::<_, DbError>(std::thread::scope(|scope| {
                            scope.spawn(|| nodes(&root)).join().unwrap()
                        }))
                    })
                    .unwrap();

                assert_eq!(seen, 1, "{kind:?}");
                assert_eq!(nodes(&root), 6, "{kind:?}");
            }
        }

        #[test]
        fn concurrent_root_should_commit_in_place_without_readers_for_small_unsynced_commits() {
            for kind in KINDS {
                let (root, _) = open(kind, true);

                insert(&root, 1).unwrap();

                assert_eq!(
                    snapshots(&root)
                        .current()
                        .meta
                        .as_ref()
                        .unwrap()
                        .graph
                        .node_count(),
                    1,
                    "{kind:?}"
                );
                assert!(
                    snapshots(&root).retired.lock().unwrap().is_empty(),
                    "{kind:?}"
                );
            }
        }

        #[test]
        fn concurrent_root_commit_with_reader_should_not_write_in_place() {
            for kind in KINDS {
                let (root, _) = open(kind, true);
                let reader = Arc::clone(&snapshots(&root).current());

                insert(&root, 1).unwrap();

                assert_eq!(
                    reader.meta.as_ref().unwrap().graph.node_count(),
                    0,
                    "{kind:?}"
                );
                assert_eq!(
                    snapshots(&root).retired.lock().unwrap().len(),
                    1,
                    "{kind:?}"
                );
            }
        }

        #[test]
        fn concurrent_root_commit_with_held_segments_should_not_write_in_place() {
            let (root, _) = open(Kind::Memory, true);
            let held = held(&root).unwrap();
            let before = held.to_vec();

            insert(&root, 1).unwrap();

            assert_eq!(held.to_vec(), before);
            assert_eq!(nodes(&root), 1);
            let (file, _) = open(Kind::File, true);
            assert!(super::held(&file).is_none());
        }

        #[test]
        fn concurrent_root_large_commit_should_not_write_in_place() {
            for kind in KINDS {
                let (root, _) = open(kind, true);
                let big = vec![1_u8; IN_PLACE as usize + 1];

                root.transaction_mut(|t| {
                    t.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[("big", big.clone()).into()]])
                            .query(),
                    )
                })
                .unwrap();

                assert_eq!(nodes(&root), 1, "{kind:?}");
                assert!(snapshots(&root).current().meta.is_ok(), "{kind:?}");
            }
        }

        #[test]
        fn concurrent_root_synced_commit_should_not_write_in_place() {
            for kind in [Kind::Mapped, Kind::File] {
                let (root, _) = open(kind, true);
                root.with_storage_mut(|storage| storage.set_sync_mode(SyncMode::Commit));

                insert(&root, 2).unwrap();

                assert_eq!(nodes(&root), 2, "{kind:?}");
            }
        }

        #[test]
        fn concurrent_root_commit_failure_should_fail_transaction() {
            let (root, platform) = open(Kind::File, true);
            root.with_storage_mut(|storage| storage.set_sync_mode(SyncMode::Commit));
            insert(&root, 1).unwrap();
            platform
                .fs()
                .set_io_error(FsOp::Write, WAL, ErrorKind::Other);

            let result = insert(&root, 1);

            platform.fs().clear_faults();
            assert!(result.is_err());
            assert_eq!(nodes(&root), 1);
            insert(&root, 1).unwrap();
            assert_eq!(nodes(&root), 2);
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_keep_snapshots_only_for_snapshotting_storage() {
                for kind in KINDS {
                    let (with, _) = open(kind, true);
                    let (without, _) = open(kind, false);

                    assert!(with.snapshots.is_some(), "{kind:?}");
                    assert!(without.snapshots.is_none(), "{kind:?}");
                }
            }

            #[test]
            fn new_with_snapshots_should_disable_spill() {
                let (root, _) = open(Kind::Memory, true);

                assert_eq!(root.with_storage(|s| s.overlay_limit()), u64::MAX);
            }

            #[test]
            fn new_with_snapshots_should_report_the_limit_of_the_storage_in_use() {
                let (root, _) = open(Kind::Memory, true);

                assert_eq!(root.info().config.overlay_limit, u64::MAX);
                assert_eq!(
                    root.info().config.overlay_limit,
                    root.with_storage(|s| s.overlay_limit())
                );
            }

            #[test]
            fn new_without_snapshots_should_keep_spill() {
                let (root, _) = open(Kind::File, false);

                assert_ne!(root.with_storage(|s| s.overlay_limit()), u64::MAX);
            }
        }

        mod transaction {
            use super::*;

            #[test]
            fn transaction_should_return_closure_result() {
                for with_snapshots in [true, false] {
                    let (root, _) = open(Kind::Memory, with_snapshots);

                    let result = root.transaction(|_| Ok::<_, DbError>(42));
                    let failed = root.transaction(|_| Err::<(), _>(err("failed")));

                    assert_eq!(result, Ok(42));
                    assert_eq!(failed, Err(err("failed")));
                }
            }

            #[test]
            fn transaction_of_an_unreadable_meta_should_fail() {
                for with_snapshots in [true, false] {
                    // GIVEN
                    let (root, platform) = open(Kind::File, with_snapshots);
                    insert(&root, 1).unwrap();
                    platform
                        .fs()
                        .set_io_error(FsOp::Read, NAME, ErrorKind::Other);
                    root.with_root_mut(|root| {
                        root.forget_meta();
                        Ok::<_, DbError>(())
                    })
                    .unwrap();

                    // WHEN
                    let read = try_nodes(&root);

                    // THEN
                    platform.fs().clear_faults();
                    let error = read.unwrap_err();
                    assert_ne!(error.ty, DbErrorType::Poisoned, "{error}");
                    assert!(!root.poisoned(), "snapshots: {with_snapshots}");
                }
            }

            #[test]
            fn transaction_of_a_poisoned_root_should_restore_it() {
                for with_snapshots in [true, false] {
                    // GIVEN
                    let (root, platform) = open(Kind::File, with_snapshots);
                    insert(&root, 1).unwrap();
                    poison(&root, &platform);

                    // WHEN
                    let read = try_nodes(&root);

                    // THEN
                    assert_eq!(read, Ok(1), "snapshots: {with_snapshots}");
                }
            }

            #[test]
            fn transaction_of_a_poisoned_root_failing_to_restore_should_fail_with_the_cause() {
                for with_snapshots in [true, false] {
                    // GIVEN
                    let (root, platform) = open(Kind::File, with_snapshots);
                    insert(&root, 1).unwrap();
                    poison(&root, &platform);
                    platform
                        .fs()
                        .set_io_error(FsOp::Read, WAL, ErrorKind::Other);

                    // WHEN
                    let read = try_nodes(&root);

                    // THEN
                    platform.fs().clear_faults();
                    let error = read.unwrap_err();
                    assert_eq!(error.category, DbErrorCategory::Storage, "{error}");
                    assert_ne!(error.ty, DbErrorType::Poisoned, "{error}");
                    assert_eq!(try_nodes(&root), Ok(1), "snapshots: {with_snapshots}");
                }
            }
        }

        mod transaction_mut {
            use super::*;

            #[test]
            fn transaction_mut_should_return_closure_result() {
                for with_snapshots in [true, false] {
                    let (root, _) = open(Kind::Memory, with_snapshots);

                    let result = root.transaction_mut(|_| Ok::<_, DbError>(42));

                    assert_eq!(result, Ok(42));
                }
            }

            #[test]
            fn transaction_mut_begin_failure_should_fail() {
                let (root, platform) = open(Kind::File, true);
                poison(&root, &platform);
                platform
                    .fs()
                    .set_io_error(FsOp::Read, WAL, ErrorKind::Other);

                let result = insert(&root, 1);

                platform.fs().clear_faults();
                assert!(result.is_err());
            }

            #[test]
            fn transaction_mut_failure_should_roll_back_and_return_it() {
                // GIVEN
                let (root, _) = open(Kind::File, false);
                insert(&root, 1).unwrap();
                root.with_storage_mut(|storage| storage.set_overlay_limit(0));

                // WHEN
                let result = run(&root, 1, true);

                // THEN
                assert_eq!(result, Err(err("closure failed")));
                assert_eq!(nodes(&root), 1);
            }

            #[test]
            fn transaction_mut_failure_with_a_failed_rollback_should_report_it() {
                // GIVEN
                let (root, platform) = open(Kind::File, false);
                insert(&root, 1).unwrap();
                root.with_storage_mut(|storage| storage.set_overlay_limit(0));
                platform
                    .fs()
                    .set_io_error(FsOp::Read, WAL, ErrorKind::Other);

                // WHEN
                let result = run(&root, 1, true);

                // THEN
                platform.fs().clear_faults();
                let error = result.unwrap_err();
                assert_eq!(error.ty, DbErrorType::Poisoned, "{error}");
                assert!(error.cause.is_some(), "{error}");
                assert_eq!(nodes(&root), 1);
            }
        }

        mod info {
            use super::*;

            #[test]
            fn info_should_follow_commits_and_storage_changes() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    let before = root.info();

                    insert(&root, 100).unwrap();
                    root.with_storage_mut(|storage| storage.set_overlay_limit(123));

                    let info = root.info();
                    assert!(before.len < info.len, "{kind:?}");
                    assert_eq!(info.name, NAME, "{kind:?}");
                    assert_eq!(
                        info.config.overlay_limit,
                        root.with_storage(|s| s.overlay_limit())
                    );
                }
            }

            #[test]
            fn info_with_poisoned_lock_should_still_return() {
                let (root, _) = open(Kind::Memory, true);
                let _ = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let _guard = root.info.lock().unwrap();
                            panic!("poison");
                        })
                        .join()
                });

                assert_eq!(root.info().name, NAME);
            }
        }

        mod with_storage {
            use super::*;

            #[test]
            fn with_storage_should_pass_storage_and_return_result() {
                let (root, _) = open(Kind::Memory, true);
                insert(&root, 1).unwrap();

                let len = root.with_storage(|storage| storage.len());

                assert_eq!(len, root.info().len);
            }
        }

        mod with_storage_mut {
            use super::*;

            #[test]
            fn with_storage_mut_should_pass_storage_and_disable_spill_with_snapshots() {
                let (root, _) = open(Kind::Memory, true);

                let limit = limit_after_setting(&root);

                assert_eq!(limit, u64::MAX);
                assert_eq!(root.with_storage(|s| s.overlay_limit()), u64::MAX);
                assert_eq!(root.info().config.overlay_limit, u64::MAX);
            }

            #[test]
            fn with_storage_mut_without_snapshots_should_keep_changes() {
                let (root, _) = open(Kind::File, false);

                let limit = limit_after_setting(&root);

                assert_eq!(limit, 5);
                assert_eq!(root.info().config.overlay_limit, 5);
            }

            #[test]
            fn with_storage_mut_should_expose_every_storage_operation() {
                let (root, platform) = open(Kind::File, true);
                insert(&root, 1).unwrap();

                root.with_storage_mut(|storage| {
                    storage.set_memory_limit(Some(1 << 20));
                    assert_eq!(storage.memory_limit(), Some(1 << 20));
                    storage.set_sync_mode(SyncMode::Commit);
                    assert_eq!(storage.sync_mode(), SyncMode::Commit);
                    storage.backup("/backup").unwrap();
                    let copy = storage.copy("/copy").unwrap();
                    assert_eq!(copy.len(), storage.len());
                    let created = Toggle::new("/created").unwrap();
                    assert_eq!(created.len(), 0);
                });

                assert!(!platform.fs().read("/backup").unwrap().is_empty());
            }
        }

        mod with_root_mut {
            use super::*;

            #[test]
            fn with_root_mut_should_return_result_and_publish_changes() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);

                    let result = root.with_root_mut(|root| {
                        raw_insert(root, 1);
                        Ok::<_, DbError>(7)
                    });

                    assert_eq!(result, Ok(7), "{kind:?}");
                    assert_eq!(nodes(&root), 1, "{kind:?}");
                }
            }

            #[test]
            fn with_root_mut_error_should_be_returned_and_root_republished() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    insert(&root, 1).unwrap();

                    let result = root.with_root_mut(|_| Err::<(), _>(err("failed")));

                    assert_eq!(result, Err(err("failed")), "{kind:?}");
                    assert_eq!(nodes(&root), 1, "{kind:?}");
                }
            }

            #[test]
            fn with_root_mut_without_snapshots_should_run_closure() {
                let (root, _) = open(Kind::Memory, false);
                insert(&root, 1).unwrap();

                let result = root.with_root_mut(|root| Ok::<_, DbError>(root.storage().len()));

                assert_eq!(result.unwrap(), root.info().len);
            }

            #[test]
            fn with_root_mut_memory_should_not_wait_for_readers() {
                let (root, _) = open(Kind::Memory, true);

                let started = std::time::Instant::now();
                let result = root.transaction(|_| root.with_root_mut(|_| Ok::<_, DbError>(())));

                assert!(result.is_ok());
                assert!(started.elapsed() < READERS_WAIT);
            }

            #[test]
            fn with_root_mut_file_with_nested_reader_should_give_up_waiting() {
                let (root, _) = open(Kind::File, true);
                insert(&root, 1).unwrap();

                let started = std::time::Instant::now();
                let result = root.transaction(|t| {
                    let before = t.node_count();
                    root.with_root_mut(|_| Ok::<_, DbError>(())).unwrap();
                    Ok::<_, DbError>((before, t.node_count()))
                });

                assert_eq!(result, Ok((1, 1)));
                assert!(READERS_WAIT <= started.elapsed());
                assert_eq!(nodes(&root), 1);
            }

            #[test]
            fn with_root_mut_file_should_wait_for_reader_to_finish() {
                let (root, _) = open(Kind::File, true);
                insert(&root, 1).unwrap();
                let released = std::sync::atomic::AtomicBool::new(false);

                let reading = std::sync::Barrier::new(2);
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        root.transaction(|_| {
                            reading.wait();
                            std::thread::sleep(std::time::Duration::from_millis(100));
                            released.store(true, Ordering::SeqCst);
                            Ok::<_, DbError>(())
                        })
                        .unwrap();
                    });
                    reading.wait();

                    root.with_root_mut(|_| {
                        assert!(released.load(Ordering::SeqCst));
                        Ok::<_, DbError>(())
                    })
                    .unwrap();
                });
            }
        }

        mod restore {
            use super::*;

            fn root_of(
                kind: Kind,
                platform: &Arc<TestPlatform>,
                nodes: u64,
                shift: Option<u32>,
            ) -> Root<Toggle> {
                let mut storage = toggle(kind, platform, true);
                storage.rename("/other").unwrap();
                let layout = shift.map_or_else(Layout::default, |page_shift| Layout {
                    page_shift,
                    ..Layout::default()
                });
                let mut root = Root::open(storage, layout).unwrap();
                raw_insert(&mut root, nodes);
                root
            }

            #[test]
            fn restore_should_replace_root_and_publish_it() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    insert(&root, 1).unwrap();
                    let platform = Arc::new(test_platform());

                    root.restore(root_of(kind, &platform, 4, None)).unwrap();

                    assert_eq!(nodes(&root), 4, "{kind:?}");
                    insert(&root, 1).unwrap();
                    assert_eq!(nodes(&root), 5, "{kind:?}");
                    assert_eq!(root.info().name, "/other", "{kind:?}");
                }
            }

            #[test]
            fn restore_without_snapshots_should_replace_root() {
                let (root, _) = open(Kind::Memory, false);
                let platform = Arc::new(test_platform());
                let mut new_root = root_of(Kind::Memory, &platform, 2, None);
                new_root.storage_mut().snapshots = false;

                root.restore(new_root).unwrap();

                assert_eq!(nodes(&root), 2);
            }

            #[test]
            fn restore_with_page_shift_mismatch_should_fail_and_keep_root() {
                let (root, _) = open(Kind::Memory, true);
                insert(&root, 1).unwrap();
                let platform = Arc::new(test_platform());
                let other = root_of(Kind::Memory, &platform, 4, Some(12));

                let result = root.restore(other);

                assert_eq!(
                    result,
                    Err(DbError::storage(
                        DbErrorType::NotAllowed,
                        "restore: page shift mismatch".to_string()
                    ))
                );
                assert_eq!(nodes(&root), 1);
            }

            #[test]
            fn restore_new_storage_should_have_spill_disabled_with_snapshots() {
                let (root, _) = open(Kind::Memory, true);
                let platform = Arc::new(test_platform());

                root.restore(root_of(Kind::Memory, &platform, 1, None))
                    .unwrap();

                assert_eq!(root.info().config.overlay_limit, u64::MAX);
            }
        }

        mod exclude_file_readers {
            use super::*;

            #[test]
            fn exclude_file_readers_without_snapshots_should_do_nothing() {
                let (root, _) = open(Kind::File, false);

                assert!(root.exclude_file_readers().is_none());
            }

            #[test]
            fn exclude_file_readers_of_memory_snapshots_should_do_nothing() {
                let (root, _) = open(Kind::Memory, true);

                assert!(root.exclude_file_readers().is_none());
            }

            #[test]
            fn exclude_file_readers_should_replace_current_with_placeholder() {
                let (root, _) = open(Kind::File, true);

                let current = root.exclude_file_readers().unwrap();

                assert!(Arc::ptr_eq(&current, &snapshots(&root).writing));
            }

            #[test]
            fn exclude_file_readers_should_wait_for_retired_snapshots() {
                let (root, _) = open(Kind::File, true);
                let reader = Arc::clone(&snapshots(&root).current());
                insert(&root, 1).unwrap();
                assert_eq!(snapshots(&root).retired.lock().unwrap().len(), 1);

                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        drop(reader);
                    });

                    let current = root.exclude_file_readers().unwrap();

                    assert!(snapshots(&root).retired.lock().unwrap().is_empty());
                    drop(current);
                });
            }
        }

        mod republish {
            use super::*;

            #[test]
            fn republish_without_current_should_do_nothing() {
                let (root, _) = open(Kind::Memory, true);
                let mut guard = root.lock_write();

                root.republish(&mut guard, None);

                assert!(!guard.published);
                drop(guard);
                assert!(snapshots(&root).current().meta.is_ok());
            }

            #[test]
            fn republish_without_storage_snapshot_should_keep_current_and_not_publish() {
                let (root, _) = open(Kind::File, true);
                root.with_storage_mut(|storage| storage.snapshots = false);
                let mut guard = root.lock_write();
                let current = root.exclude_file_readers();

                root.republish(&mut guard, current);

                assert!(!guard.published);
            }
        }

        mod publish_in_place {
            use super::*;

            #[test]
            fn publish_in_place_without_in_place_write_should_do_nothing() {
                let (root, _) = open(Kind::Memory, true);
                let mut guard = root.lock_write();

                root.publish_in_place(None, &mut guard);

                assert!(!guard.published);
            }

            #[test]
            fn publish_in_place_without_storage_snapshot_should_leave_placeholder_unpublished() {
                let (root, _) = open(Kind::Memory, true);
                let mut guard = root.lock_write();
                let current = snapshots(&root).current();
                guard.root.storage_mut().snapshots = false;
                let in_place = Some(InPlace {
                    current,
                    spare: Some(Arc::new(Meta::default())),
                });

                root.publish_in_place(in_place, &mut guard);

                assert!(!guard.published);
                assert!(snapshots(&root).spare.lock().unwrap().is_some());
            }
        }

        mod write_in_place {
            use super::*;

            #[test]
            fn write_in_place_without_snapshots_should_be_none() {
                let (root, _) = open(Kind::Memory, false);
                let mut guard = root.lock_write();
                let transaction = TransactionMut::new(guard.root.begin().unwrap());

                assert!(root.write_in_place(&transaction).is_none());
            }

            #[test]
            fn write_in_place_failed_transaction_should_be_none() {
                let (root, _) = open(Kind::Memory, true);
                let mut guard = root.lock_write();
                let mut transaction = TransactionMut::new(guard.root.begin().unwrap());
                let _ =
                    transaction.exec_mut(QueryBuilder::insert().edges().from(98).to(99).query());

                assert!(root.write_in_place(&transaction).is_none());
            }

            #[test]
            fn write_in_place_should_hold_slot_until_published() {
                for kind in KINDS {
                    let (root, _) = open(kind, true);
                    let mut guard = root.lock_write();
                    let transaction = TransactionMut::new(guard.root.begin().unwrap());

                    let in_place = root.write_in_place(&transaction);

                    assert!(in_place.is_some(), "{kind:?}");
                    let in_place = in_place.unwrap();
                    assert!(
                        Arc::ptr_eq(&in_place.current, &snapshots(&root).writing),
                        "{kind:?}"
                    );
                }
            }
        }
    }

    mod snapshot_view {
        use super::*;

        mod view {
            use super::*;

            mod len {
                use super::*;

                #[test]
                fn len_should_be_len_of_snapshot_bytes() {
                    for kind in KINDS {
                        let (root, _) = open(kind, true);
                        insert(&root, 10).unwrap();
                        let snapshot = Arc::clone(&snapshots(&root).current());

                        let view = SnapshotView(&snapshot.bytes);

                        assert_eq!(view.len(), root.info().len, "{kind:?}");
                    }
                }
            }

            mod read {
                use super::*;

                #[test]
                fn read_should_return_snapshot_bytes() {
                    for kind in KINDS {
                        let (root, _) = open(kind, true);
                        insert(&root, 10).unwrap();
                        let snapshot = Arc::clone(&snapshots(&root).current());
                        let view = SnapshotView(&snapshot.bytes);
                        let expected = root.with_storage(|s| s.read(0, s.len()).unwrap().to_vec());

                        assert_eq!(
                            view.read(0, view.len()).unwrap().to_vec(),
                            expected,
                            "{kind:?}"
                        );
                        assert!(view.read(view.len(), 0).unwrap().is_empty(), "{kind:?}");
                    }
                }

                #[test]
                fn read_out_of_bounds_should_fail() {
                    for kind in KINDS {
                        let (root, _) = open(kind, true);
                        let snapshot = Arc::clone(&snapshots(&root).current());
                        let view = SnapshotView(&snapshot.bytes);
                        let len = view.len();

                        for (pos, count) in [(0, len + 1), (len, 1), (u64::MAX, 2), (1, u64::MAX)] {
                            let error = view.read(pos, count).unwrap_err();

                            assert_eq!(
                                error.ty,
                                DbErrorType::OutOfBounds,
                                "{kind:?}, {pos}, {count}"
                            );
                            assert!(error.description.starts_with("Snapshot read ("), "{kind:?}");
                        }
                    }
                }

                #[test]
                fn read_file_snapshot_failure_should_fail() {
                    let (root, platform) = open(Kind::File, true);
                    insert(&root, 10).unwrap();
                    let snapshot = Arc::clone(&snapshots(&root).current());
                    let view = SnapshotView(&snapshot.bytes);
                    platform
                        .fs()
                        .set_io_error(FsOp::Read, NAME, ErrorKind::Other);

                    assert!(view.read(0, 1).is_err());
                }
            }
        }
    }
}
