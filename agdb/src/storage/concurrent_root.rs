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
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockWriteGuard};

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
        let info = StorageInfo::of(root.storage());
        let snapshots = Snapshot::of(&root, |meta| Arc::new(meta.detached())).map(|snapshot| {
            root.storage_mut().disable_spill();
            Snapshots::new(snapshot)
        });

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
            let snapshot = Arc::clone(&snapshots.current());
            let view = SnapshotView(&snapshot.bytes);

            return match &snapshot.meta {
                Ok(meta) => f(&Transaction::new(
                    ReadView::Concurrent(&view),
                    Cow::Borrowed(&**meta),
                )),
                Err(error) => f(&Transaction::failed(
                    ReadView::Concurrent(&view),
                    error.clone(),
                )),
            };
        }

        let root = self.root.read().expect("ConcurrentRoot root lock poisoned");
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
        let result = f(&mut transaction)?;
        let in_place = self.write_in_place(&transaction);
        let committed = transaction.commit();
        self.publish_in_place(in_place, &mut guard);
        committed.map_err(E::from)?;
        Ok(result)
    }

    fn write_in_place(&self, transaction: &TransactionMut<'_, S>) -> Option<InPlace<'_>> {
        let snapshots = self.snapshots.as_ref()?;
        let mut current = snapshots.current();

        // WHY: with no reader (the slot and the storage hold the bytes) a commit writes
        // in place. The slot stays locked until `publish_in_place`, so readers wait
        // rather than see the placeholder or unflushed bytes, hence only small unsynced commits.
        if Arc::strong_count(&current) == 1
            && let Some((written, SyncMode::None)) = transaction.written()
            && written <= IN_PLACE
            && match &current.bytes {
                StorageSnapshot::Segments(bytes) => bytes.holders() == 2,
                // WHY: last, as it stops recording the old bytes that no reader can need.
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
        let root = self.root.read().expect("ConcurrentRoot root lock poisoned");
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

        // WHY: a reader nested in the caller's own read would never end; after the wait
        // replacing the file fails cleanly instead of deadlocking.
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

        // WHY: drop the old snapshot now (unless readers hold it) so `f` can replace its file.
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

    fn lock_write(&self) -> WriteGuard<'_, S> {
        WriteGuard {
            parent: self,
            root: self
                .root
                .write()
                .expect("ConcurrentRoot root lock poisoned"),
            published: false,
        }
    }
}

struct InPlace<'a> {
    current: MutexGuard<'a, Arc<Snapshot>>,
    spare: Option<Arc<Meta>>,
}

struct SnapshotView<'a>(&'a StorageSnapshot);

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
