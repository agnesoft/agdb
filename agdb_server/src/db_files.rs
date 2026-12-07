//! The files of the user databases: the open handles, the locks of their parts and the journal of
//! the operations that create, replace, move or remove them. An operation takes all its locks at
//! its start (`DbFiles::acquire`) and works on the files through the returned `Held`. A journaled
//! operation writes its record before it touches a file and is undone before its commit point or
//! finished after it, at once on a failure or by the recovery at startup and `/admin/optimize`.
//!
//! A memory database is durable only in its backup, so a backup stamps it before writing and
//! restores its stamp if writing fails, while a file database is stamped after its backup.

pub(crate) mod audit;
pub(crate) mod backup;
pub(crate) mod journal;
pub(crate) mod locks;
pub(crate) mod snapshot;
pub(crate) mod user_db;

use crate::config::Config;
use crate::error_code::ErrorCode;
use crate::password::RESERVED_USERNAMES;
use crate::server_db::Database;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerDb;
use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_error::unavailable_fault;
use crate::server_state::ServerPlatform;
use crate::utilities::is_not_found;
use crate::utilities::is_own_file_name;
use crate::utilities::move_entry;
use crate::utilities::now_secs;
use crate::utilities::remove_any;
use crate::utilities::remove_file_if_exists;
use crate::utilities::sync_parents;
use crate::utilities::unix_secs;
use agdb::QueryResult;
use agdb::StableHash;
use agdb_api::DbAudit;
use agdb_api::DbKind;
use agdb_api::DbResource;
use agdb_api::Queries;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::PlatformImpl;
use agplatform::WriteFile;
use axum::http::StatusCode;
use journal::Commit;
use journal::JOURNAL_FILE;
use journal::Journal;
use journal::Record;
use journal::STAGING_DIR;
use journal::Step;
use locks::ALL;
use locks::Guards;
use locks::LockSet;
use locks::LockTable;
use locks::Part;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Read;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::RwLock;
use user_db::UserDb;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, agdb::DbSerialize)]
pub(crate) struct DbName {
    pub(crate) owner: String,
    pub(crate) db: String,
}

impl DbName {
    pub(crate) fn new(owner: &str, db: &str) -> Self {
        Self {
            owner: owner.to_string(),
            db: db.to_string(),
        }
    }
}

pub(crate) enum Slot<P: ServerPlatform = PlatformImpl> {
    Open(UserDb<P>),
    Unavailable(DbKind, String),
}

pub(crate) const FREE_SPACE_RESERVE: u64 = 64 * 1024 * 1024;
pub(crate) const FREE_SPACE_TTL: Duration = Duration::from_secs(1);
const FREE_SPACE_WAIT: Duration = Duration::from_secs(1);
const HASH_CHUNK: usize = 1024 * 1024;

#[derive(Default)]
struct FreeSpace {
    last: Mutex<Option<(Instant, u64)>>,
    reading: AtomicBool,
}

pub(crate) struct DbFiles<P: ServerPlatform = PlatformImpl> {
    handles: Arc<Mutex<HashMap<DbName, Slot<P>>>>,
    locks: Arc<LockTable>,
    journal: Journal<P>,
    active: Arc<Mutex<HashSet<u64>>>,
    node: Arc<tokio::sync::Mutex<()>>,
    // Apply and resource recovery take read access. Backup and journal retry need a stable view.
    pub(crate) changes: Arc<RwLock<()>>,
    server_db: ServerDb<P>,
    pub(crate) config: Config,
    pub(crate) platform: Arc<P>,
    index: u64,
    lost_audit_entries: Arc<AtomicU64>,
    free_space: Arc<FreeSpace>,
}

impl<P: ServerPlatform> Clone for DbFiles<P> {
    fn clone(&self) -> Self {
        Self {
            handles: self.handles.clone(),
            locks: self.locks.clone(),
            journal: self.journal.clone(),
            active: self.active.clone(),
            node: self.node.clone(),
            changes: self.changes.clone(),
            server_db: self.server_db.clone(),
            config: self.config.clone(),
            platform: self.platform.clone(),
            index: self.index,
            lost_audit_entries: self.lost_audit_entries.clone(),
            free_space: self.free_space.clone(),
        }
    }
}

pub(crate) struct Held<P: ServerPlatform = PlatformImpl> {
    files: DbFiles<P>,
    _guards: Arc<Guards>,
}

impl<P: ServerPlatform> Deref for Held<P> {
    type Target = DbFiles<P>;

    fn deref(&self) -> &DbFiles<P> {
        &self.files
    }
}

pub(crate) struct Staged {
    pub(crate) id: u64,
    pub(crate) record: Record,
    pub(crate) root: PathBuf,
}

struct Paths {
    main: PathBuf,
    wal: PathBuf,
    backup: PathBuf,
    audit: PathBuf,
    audit_legacy: PathBuf,
    backup_audit: PathBuf,
    backup_audit_legacy: PathBuf,
}

/// Where an action copies the audit of a db.
pub(crate) enum AuditCopy {
    Backup,
    Restore,
    To(DbName),
}

impl Paths {
    fn new(name: &DbName, data_dir: &Path) -> Self {
        let (owner, db) = (name.owner.as_str(), name.db.as_str());
        let dir = data_dir.join(owner);
        Self {
            main: dir.join(db),
            wal: dir.join(format!(".{db}")),
            backup: dir.join(BACKUP_DIR).join(format!("{db}.bak")),
            audit: dir.join(AUDIT_DIR).join(db),
            audit_legacy: dir.join(AUDIT_DIR).join(format!("{db}.log")),
            backup_audit: dir.join(BACKUP_DIR).join(format!("{db}.audit")),
            backup_audit_legacy: dir.join(BACKUP_DIR).join(format!("{db}.log")),
        }
    }

    fn current(&self) -> [&PathBuf; 5] {
        [
            &self.main,
            &self.wal,
            &self.backup,
            &self.audit,
            &self.backup_audit,
        ]
    }

    fn legacy(&self) -> [&PathBuf; 2] {
        [&self.audit_legacy, &self.backup_audit_legacy]
    }

    fn removals(&self) -> Vec<Step> {
        self.current()
            .iter()
            .map(|path| Step::Remove(text(path)))
            .chain(
                self.legacy()
                    .iter()
                    .map(|path| Step::RemoveFile(text(path))),
            )
            .collect()
    }
}

pub(crate) async fn new<P: ServerPlatform>(
    platform: Arc<P>,
    config: Config,
    server_db: &ServerDb<P>,
) -> ServerResult<DbFiles<P>> {
    platform.fs().create_dir_all(&config.data_dir)?;
    let journal = Journal::new(
        platform.clone(),
        &Path::new(&config.data_dir)
            .join(JOURNAL_FILE)
            .to_string_lossy(),
        config.storage,
    )?;

    let db_files = DbFiles {
        handles: Arc::default(),
        locks: Arc::default(),
        journal,
        active: Arc::default(),
        node: Arc::default(),
        changes: Arc::default(),
        server_db: server_db.clone(),
        config,
        platform,
        index: 0,
        lost_audit_entries: Arc::default(),
        free_space: Arc::default(),
    };

    for (id, mut record) in db_files.journal.pending()? {
        if let Err(e) = db_files.resolve(id, &mut record).await {
            crate::warn!(
                "The journal record {id} of {:?} could not be recovered and stays pending: {}",
                record.names,
                e.description
            );
        }
    }

    db_files.reload().await?;

    Ok(db_files)
}

impl<P: ServerPlatform> DbFiles<P> {
    fn fs(&self) -> &P::Fs {
        self.platform.fs()
    }

    fn data_dir(&self) -> &Path {
        Path::new(&self.config.data_dir)
    }

    fn paths(&self, name: &DbName) -> Paths {
        Paths::new(name, self.data_dir())
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<DbName, Slot<P>>> {
        self.handles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn actives(&self) -> MutexGuard<'_, HashSet<u64>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn preflight(&self, needed: u64) -> ServerResult {
        let Some(available) = self.available_space().await else {
            return Ok(());
        };

        if available < needed.saturating_add(FREE_SPACE_RESERVE) {
            return Err(ServerError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                &format!(
                    "insufficient storage: {available} bytes available, {needed} needed besides the reserve of {FREE_SPACE_RESERVE}"
                ),
            ));
        }

        Ok(())
    }

    async fn available_space(&self) -> Option<u64> {
        let clock = self.platform.clock();
        let last = *self
            .free_space
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        if let Some((at, available)) = last
            && clock.instant() < at + FREE_SPACE_TTL
        {
            return Some(available);
        }

        if self.free_space.reading.swap(true, Ordering::AcqRel) {
            return last.map(|(_, available)| available);
        }

        let platform = self.platform.clone();
        let free_space = self.free_space.clone();
        let dir = self.data_dir().to_path_buf();
        let read = tokio::task::spawn_blocking(move || {
            let available = platform.fs().available_space(&dir).ok();
            let mut last = free_space
                .last
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *last = available.map(|available| (platform.clock().instant(), available));
            free_space.reading.store(false, Ordering::Release);
            available
        });

        match clock.timeout(FREE_SPACE_WAIT, read).await {
            Some(Ok(available)) => available,
            _ => last.map(|(_, available)| available),
        }
    }

    pub(crate) fn lost_audit_entries(&self) -> u64 {
        self.lost_audit_entries.load(Ordering::Relaxed)
    }

    pub(crate) fn at(&self, index: u64) -> Self {
        Self {
            index,
            ..self.clone()
        }
    }

    pub(crate) async fn acquire(&self, set: LockSet) -> Held<P> {
        Held {
            files: self.clone(),
            _guards: Arc::new(self.locks.acquire(set).await),
        }
    }

    pub(crate) fn node_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.node.clone()
    }

    pub(crate) async fn db_stamp(&self, name: &DbName) -> ServerResult<Option<u64>> {
        let user_db = match self.slots().get(name) {
            Some(Slot::Open(user_db)) => user_db.clone(),
            _ => return Ok(None),
        };
        user_db.stamp().map(Some)
    }

    pub(crate) async fn set_db_stamp(&self, name: &DbName, stamp: u64) -> ServerResult {
        self.handle(name)?.set_stamp(stamp)
    }

    pub(crate) async fn is_open(&self, name: &DbName) -> bool {
        matches!(self.slots().get(name), Some(Slot::Open(_)))
    }

    pub(crate) async fn names(&self) -> Vec<DbName> {
        let mut names: Vec<DbName> = self.slots().keys().cloned().collect();
        names.sort();
        names
    }

    pub(crate) async fn exec(
        &self,
        owner: &str,
        db: &str,
        queries: Queries,
    ) -> ServerResult<Vec<QueryResult>> {
        let name = DbName::new(owner, db);
        let _held = self.acquire(LockSet::new().read(&name, &[Part::Db])).await;
        self.handle(&name)?.exec(queries)
    }

    pub(crate) async fn db_size(&self, owner: &str, db: &str) -> ServerResult<u64> {
        let name = DbName::new(owner, db);
        let _held = self.acquire(LockSet::new().read(&name, &[Part::Db])).await;
        Ok(self.handle(&name)?.size())
    }

    /// The bytes of the audit of `owner/db` the `copy` copies.
    pub(crate) async fn audit_copy_size(
        &self,
        owner: &str,
        db: &str,
        copy: AuditCopy,
    ) -> ServerResult<u64> {
        let name = DbName::new(owner, db);
        let _held = self
            .acquire(LockSet::new().read(&name, &[Part::Audit]))
            .await;
        let paths = self.paths(&name);
        let (src, dst) = match copy {
            AuditCopy::Backup => (paths.audit, paths.backup_audit),
            AuditCopy::Restore => (paths.backup_audit, paths.audit),
            AuditCopy::To(to) => (paths.audit, self.paths(&to).audit),
        };
        audit::sync_size(self.fs(), &src, &dst)
    }

    pub(crate) async fn audit(&self, owner: &str, db: &str) -> ServerResult<DbAudit> {
        let name = DbName::new(owner, db);
        let _held = self
            .acquire(LockSet::new().read(&name, &[Part::Audit]))
            .await;
        let dir = self.paths(&name).audit;
        let platform = self.platform.clone();
        Ok(DbAudit(
            tokio::task::spawn_blocking(move || audit::read(platform.fs(), &dir)).await??,
        ))
    }

    pub(crate) async fn reload(&self) -> ServerResult {
        let pending = self.pending_names()?;
        let mut slots = HashMap::new();

        for db in self.server_db.dbs().await? {
            let name = db.name();
            let slot = if pending.contains(&name) {
                Slot::Unavailable(db.db_type, "a file operation is pending".to_string())
            } else {
                slot(&name, db.db_type, self.open_db(&name, db.db_type))
            };
            slots.insert(name, slot);
        }

        *self.slots() = slots;
        Ok(())
    }

    pub(crate) async fn retry_pending(&self) -> ServerResult {
        let node = self.node.clone();
        let _node = node.lock().await;
        let _changes = self.changes.write().await;

        for (id, record) in self.journal.pending()? {
            if self.actives().contains(&id) {
                continue;
            }
            let held = self.acquire(write_all(&record.names)).await;
            if let Err(e) = held.retry(id).await {
                crate::warn!(
                    "The journal record {id} of {:?} stays pending: {}",
                    record.names,
                    e.description
                );
            }
        }

        for name in self.names().await {
            if !self.is_open(&name).await {
                let held = self.acquire(write_all(std::slice::from_ref(&name))).await;
                if let Err(e) = held.reopen(&name) {
                    crate::warn!(
                        "'{}/{}' is still unavailable: {}",
                        name.owner,
                        name.db,
                        e.description
                    );
                }
            }
        }

        Ok(())
    }

    pub(crate) async fn stage(&self, names: Vec<DbName>) -> ServerResult<Staged> {
        let record = Record::new(names, true, Commit::Record(false));
        let id = self.begin(&record)?;
        let root = self.staging(id);
        if let Err(e) = self.fs().create_dir_all(&root) {
            return Err(self.abort(id, &record, e.into()).await);
        }
        Ok(Staged { id, record, root })
    }

    pub(crate) async fn discard(&self, staged: Staged, error: ServerError) -> ServerError {
        self.abort(staged.id, &staged.record, error).await
    }

    fn handle(&self, name: &DbName) -> ServerResult<UserDb<P>> {
        match self.slots().get(name) {
            Some(Slot::Open(user_db)) => Ok(user_db.clone()),
            Some(Slot::Unavailable(_, error)) => Err(unavailable_fault(&format!(
                "db unavailable: {}/{}: {error}",
                name.owner, name.db
            ))),
            None => Err(db_not_found(name)),
        }
    }

    pub(crate) fn close(&self, name: &DbName, kind: DbKind, reason: &str) {
        self.slots()
            .insert(name.clone(), Slot::Unavailable(kind, reason.to_string()));
    }

    fn open_db(&self, name: &DbName, kind: DbKind) -> ServerResult<UserDb<P>> {
        let paths = self.paths(name);
        self.fs()
            .create_dir_all(self.data_dir().join(&name.owner))?;
        self.migrate_audit(&paths)?;
        if kind == DbKind::Memory
            && !self.fs().exists(&paths.main)?
            && self.fs().exists(&paths.backup)?
        {
            self.fs().copy(&paths.backup, &paths.main)?;
        }
        let user_db = UserDb::new(
            &self.platform,
            &text(&paths.main),
            kind,
            self.config.storage,
        )?;
        if kind == DbKind::Memory {
            remove_file_if_exists(self.fs(), &paths.main)?;
        }
        Ok(user_db)
    }

    fn reopen(&self, name: &DbName) -> ServerResult<UserDb<P>> {
        let kind = match self.slots().get(name) {
            Some(Slot::Open(user_db)) => return Ok(user_db.clone()),
            Some(Slot::Unavailable(kind, _)) => *kind,
            None => return Err(db_not_found(name)),
        };
        if self.pending_names()?.contains(name) {
            return Err(unavailable_fault(&format!(
                "db unavailable: {}/{}: a file operation is pending",
                name.owner, name.db
            )));
        }
        let opened = self.open_db(name, kind);
        let (slot, result) = slot_result(name, kind, opened);
        self.slots().insert(name.clone(), slot);
        result
    }

    fn migrate_audit(&self, paths: &Paths) -> ServerResult {
        audit::migrate(self.fs(), &paths.audit_legacy, &paths.audit)?;
        audit::migrate(self.fs(), &paths.backup_audit_legacy, &paths.backup_audit)
    }

    fn stamp_handle(&self, name: &DbName) -> ServerResult {
        let user_db = self.handle(name)?;
        if let Err(e) = user_db.set_stamp(self.index) {
            return Err(self.faulted(name, user_db, e));
        }
        Ok(())
    }

    fn faulted(&self, name: &DbName, user_db: UserDb<P>, error: ServerError) -> ServerError {
        let kind = user_db.1;
        drop(user_db);
        if kind != DbKind::Memory {
            self.close(name, kind, &error.description);
        }
        error
    }

    fn stamp_phase(&self, name: &DbName, kind: DbKind) -> Vec<Vec<Step>> {
        vec![vec![Step::Stamp(name.clone(), kind, self.index)]]
    }

    fn staging(&self, id: u64) -> PathBuf {
        self.data_dir().join(STAGING_DIR).join(id.to_string())
    }

    fn pending_names(&self) -> ServerResult<HashSet<DbName>> {
        Ok(self
            .journal
            .pending()?
            .into_iter()
            .filter(|(_, record)| record.owned)
            .flat_map(|(_, record)| record.names)
            .collect())
    }

    fn begin(&self, record: &Record) -> ServerResult<u64> {
        let mut active = self.actives();
        let id = self.journal.begin(record)?;
        active.insert(id);
        Ok(id)
    }

    fn save(&self, id: u64, record: &Record) -> ServerResult {
        self.journal.save(id, record)
    }

    fn end(&self, id: u64) {
        let removed = remove_any(self.fs(), &self.staging(id));
        let mut active = self.actives();
        let ended = removed.and_then(|()| self.journal.end(id));
        active.remove(&id);
        if let Err(e) = ended {
            crate::warn!(
                "The journal record {id} could not be ended and is retried: {}",
                e.description
            );
        }
    }

    fn release(&self, id: u64) {
        self.actives().remove(&id);
    }

    async fn abort(&self, id: u64, record: &Record, error: ServerError) -> ServerError {
        if let Err(e) = self.undo(id, record).await {
            crate::warn!(
                "The journal record {id} of {:?} could not be undone and stays pending: {}",
                record.names,
                e.description
            );
        }
        error
    }

    async fn undo(&self, id: u64, record: &Record) -> ServerResult {
        for step in &record.undo {
            if let Err(e) = self.run(step).await {
                self.release(id);
                return Err(e);
            }
        }
        self.end(id);
        Ok(())
    }

    async fn finish(&self, id: u64, record: &mut Record) -> ServerResult {
        while (record.done as usize) < record.finish.len() {
            let phase = record.finish[record.done as usize].clone();
            for step in &phase {
                if let Err(e) = self.run(step).await {
                    if self.lost(step) {
                        crate::warn!(
                            "The journal record {id} of {:?} lost its staged entry and is rolled back: {}",
                            record.names,
                            e.description
                        );
                        return Err(self.abort(id, record, e).await);
                    }
                    self.release(id);
                    return Err(e);
                }
            }
            record.done += 1;
            if let Err(e) = self.save(id, record) {
                self.release(id);
                return Err(e);
            }
        }
        self.end(id);
        Ok(())
    }

    async fn resolve(&self, id: u64, record: &mut Record) -> ServerResult {
        self.actives().insert(id);
        let committed = match self.committed(&record.commit).await {
            Ok(committed) => committed,
            Err(e) => {
                self.release(id);
                return Err(e);
            }
        };
        if committed {
            self.finish(id, record).await
        } else {
            self.undo(id, record).await
        }
    }

    fn lost(&self, step: &Step) -> bool {
        let absent = |path: &String| self.fs().exists(path).is_ok_and(|exists| !exists);
        matches!(step, Step::MoveRequired(from, to) if absent(from) && absent(to))
    }

    async fn settled(&self, id: u64, record: &mut Record) -> ServerResult {
        match self.resolve(id, record).await {
            Err(e) if self.is_pending(id) => Err(e),
            _ => Ok(()),
        }
    }

    fn is_pending(&self, id: u64) -> bool {
        self.journal.pending().map_or(true, |pending| {
            pending.iter().any(|(pending, _)| *pending == id)
        })
    }

    async fn committed(&self, commit: &Commit) -> ServerResult<bool> {
        let kind = async |name: &DbName| {
            self.server_db.dbs().await.map(|dbs| {
                dbs.into_iter()
                    .find(|db| db.name() == *name)
                    .map(|db| db.db_type)
            })
        };
        match commit {
            Commit::Record(committed) => Ok(*committed),
            Commit::Added(name) => kind(name).await.map(|kind| kind.is_some()),
            Commit::Deleted(name) => kind(name).await.map(|kind| kind.is_none()),
            Commit::UserDeleted(user) => self
                .server_db
                .find_user_id(user)
                .await
                .map(|id| id.is_none()),
            Commit::Converted(name, to) => kind(name).await.map(|kind| kind == Some(*to)),
        }
    }

    async fn run(&self, step: &Step) -> ServerResult {
        let fs = self.fs();
        match step {
            Step::Move(from, to) => {
                if fs.exists(from)? {
                    remove_any(fs, Path::new(to))?;
                    move_entry(fs, Path::new(from), Path::new(to))?;
                }
                Ok(())
            }
            Step::MoveRequired(from, to) => {
                if fs.exists(from)? {
                    remove_any(fs, Path::new(to))?;
                    move_entry(fs, Path::new(from), Path::new(to))
                } else if fs.exists(to)? {
                    sync_parents(fs, &[Path::new(to), Path::new(from)])
                } else {
                    Err(crate::server_error::storage_error(&format!(
                        "missing staged file '{from}' for '{to}'"
                    )))
                }
            }
            Step::MoveFile(from, to) => {
                if is_file(fs, Path::new(from))? {
                    remove_any(fs, Path::new(to))?;
                    move_entry(fs, Path::new(from), Path::new(to))?;
                }
                Ok(())
            }
            Step::Remove(path) => remove_synced(fs, Path::new(path)),
            Step::RemoveFile(path) => {
                if is_file(fs, Path::new(path))? {
                    remove_synced(fs, Path::new(path))?;
                }
                Ok(())
            }
            Step::SyncAudit(src, dst) => audit::sync(fs, Path::new(src), Path::new(dst)),
            Step::TrimAudit(dir, first_day) => audit::trim(fs, Path::new(dir), *first_day),
            Step::Stamp(name, kind, index) => self.stamp_db(name, *kind, *index),
            Step::ReplaceServer(source) => {
                self.server_db
                    .replace(Path::new(source), &self.data_dir().join(SERVER_DB_FILE))
                    .await
            }
        }
    }

    fn stamp_db(&self, name: &DbName, kind: DbKind, index: u64) -> ServerResult {
        let open = match self.slots().get(name) {
            Some(Slot::Open(user_db)) => Some(user_db.clone()),
            _ => None,
        };
        match open {
            Some(user_db) => user_db.set_stamp(index),
            None if kind == DbKind::Memory => Ok(()),
            None => {
                let user_db = self.open_db(name, kind)?;
                user_db.set_stamp(index)?;
                self.slots().insert(name.clone(), Slot::Open(user_db));
                Ok(())
            }
        }
    }

    async fn settle(&self, names: &[DbName]) -> ServerResult {
        for (id, mut record) in self.journal.pending()? {
            if self.actives().contains(&id)
                || record.names.is_empty()
                || !record.names.iter().all(|n| names.contains(n))
            {
                continue;
            }
            if let Err(e) = self.resolve(id, &mut record).await {
                if !record.owned {
                    return Err(e);
                }
                crate::warn!(
                    "The journal record {id} of {:?} could not be recovered, its files are taken over: {}",
                    record.names,
                    e.description
                );
                self.end(id);
            }
        }
        Ok(())
    }

    fn drop_owned(&self, name: &DbName, preserve_restore: bool) -> ServerResult {
        for (id, record) in self.journal.pending()? {
            if record.owned && !self.actives().contains(&id) && record.names.contains(name) {
                if preserve_restore
                    && record
                        .finish
                        .iter()
                        .flatten()
                        .any(|step| matches!(step, Step::MoveRequired(..)))
                {
                    return Err(unavailable_fault("restore is pending in the file journal"));
                }
                self.end(id);
            }
        }
        Ok(())
    }

    /// The hash of the files [`Held::add_db`] opens the db `name` of `kind` from, `None` if they
    /// are missing or empty.
    pub(crate) fn files_hash(&self, name: &DbName, kind: DbKind) -> ServerResult<Option<u64>> {
        let paths = self.paths(name);
        let files = if self.opens_backup(&paths, kind)? {
            vec![&paths.backup]
        } else {
            vec![&paths.main, &paths.wal]
        };
        let mut hashes = vec![];
        for path in files {
            hashes.push(if self.fs().exists(path)? {
                file_hash(self.fs(), path)?
            } else {
                None
            });
        }

        Ok(hashes.iter().any(Option::is_some).then(|| {
            hashes
                .into_iter()
                .map(|hash| hash.unwrap_or_default())
                .collect::<Vec<u64>>()
                .stable_hash()
        }))
    }

    fn opens_backup(&self, paths: &Paths, kind: DbKind) -> ServerResult<bool> {
        Ok(kind == DbKind::Memory
            && !self.fs().exists(&paths.main)?
            && self.fs().exists(&paths.backup)?)
    }
}

impl<P: ServerPlatform> Held<P> {
    pub(crate) fn at(&self, index: u64) -> Self {
        Self {
            files: self.files.at(index),
            _guards: self._guards.clone(),
        }
    }

    async fn retry(&self, id: u64) -> ServerResult {
        let Some((_, mut record)) = self
            .journal
            .pending()?
            .into_iter()
            .find(|(pending, _)| *pending == id)
        else {
            return Ok(());
        };
        let replaces_server = record
            .finish
            .iter()
            .flatten()
            .any(|step| matches!(step, Step::ReplaceServer(_)));
        self.settled(id, &mut record).await?;
        if replaces_server {
            return self.reload().await;
        }
        if record.owned {
            for name in &record.names {
                if self.slots().contains_key(name) {
                    let _ = self.reopen(name);
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn recover_db(&self, name: &DbName) -> ServerResult {
        self.settle_own(name).await?;
        self.reopen(name).map(drop)
    }

    async fn settle_own(&self, name: &DbName) -> ServerResult {
        for (id, mut record) in self.journal.pending()? {
            if !self.actives().contains(&id) && record.names == [name.clone()] {
                self.settled(id, &mut record).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn accept_db(&self, name: &DbName) -> ServerResult {
        self.drop_owned(name, true)?;
        if self.slots().contains_key(name) {
            let _ = self.reopen(name);
        }
        Ok(())
    }

    /// The hash of the files of the db `name` once its pending changes settle, see
    /// [`DbFiles::files_hash`].
    pub(crate) async fn settled_files_hash(
        &self,
        name: &DbName,
        kind: DbKind,
    ) -> ServerResult<Option<u64>> {
        validate_db_name(name)?;
        self.settle(std::slice::from_ref(name)).await?;
        self.files_hash(name, kind)
    }

    /// Adds the db `name` over its files, which must hash to `files`, those of the leader.
    pub(crate) async fn add_db(
        &self,
        name: &DbName,
        kind: DbKind,
        files: Option<u64>,
        commit: impl AsyncFnOnce(u64) -> ServerResult,
    ) -> ServerResult {
        validate_db_name(name)?;
        self.settle(std::slice::from_ref(name)).await?;
        if self.files_hash(name, kind)? != files {
            return Err(storage_error(&format!(
                "the files of {}/{} differ from the leader's",
                name.owner, name.db
            )));
        }
        let paths = self.paths(name);
        let mut undo = vec![];
        for path in [&paths.main, &paths.wal] {
            if !self.fs().exists(path)? {
                undo.push(Step::Remove(text(path)));
            }
        }
        let record = Record::new(vec![name.clone()], false, Commit::Added(name.clone())).undo(undo);
        let id = self.begin(&record)?;

        let added = async {
            self.fs()
                .create_dir_all(self.data_dir().join(&name.owner))?;
            self.migrate_audit(&paths)?;
            let from_backup = self.opens_backup(&paths, kind)?;
            if from_backup {
                self.fs().copy(&paths.backup, &paths.main)?;
            }
            let user_db = UserDb::new(
                &self.platform,
                &text(&paths.main),
                kind,
                self.config.storage,
            );
            if from_backup {
                remove_file_if_exists(self.fs(), &paths.main)?;
            }
            let user_db = user_db.map_err(db_invalid)?;
            let backup = if self.fs().exists(&paths.backup)? {
                unix_secs(self.platform.clock())?
            } else {
                0
            };
            self.slots().insert(name.clone(), Slot::Open(user_db));
            self.stamp_handle(name)?;
            Ok::<_, ServerError>(backup)
        }
        .await;

        let result = match added {
            Ok(backup) => commit(backup).await,
            Err(e) => Err(e),
        };

        match result {
            Ok(()) => {
                self.end(id);
                Ok(())
            }
            Err(e) => {
                self.slots().remove(name);
                Err(self.abort(id, &record, e).await)
            }
        }
    }

    pub(crate) async fn copy_db(
        &self,
        from: &DbName,
        to: &DbName,
        commit: impl AsyncFnOnce() -> ServerResult,
    ) -> ServerResult {
        validate_db_name(to)?;
        self.settle(std::slice::from_ref(to)).await?;
        let target = self.paths(to);
        if self.fs().exists(&target.main).map_err(invalid_target)? {
            return Err(ErrorCode::DbExists.into());
        }
        self.fs()
            .create_dir_all(self.data_dir().join(&to.owner))
            .map_err(invalid_target)?;

        let user_db = self.handle(from)?;
        let mut undo = vec![Step::Remove(text(&target.main))];
        for path in [&target.wal, &target.audit] {
            if !self.fs().exists(path)? {
                undo.push(Step::Remove(text(path)));
            }
        }
        let record = Record::new(vec![to.clone()], false, Commit::Added(to.clone())).undo(undo);
        let id = self.begin(&record)?;

        let copied = async {
            let cloned = user_db.0.copy(&text(&target.main))?;
            audit::sync(self.fs(), &self.paths(from).audit, &target.audit)?;
            self.slots()
                .insert(to.clone(), Slot::Open(UserDb(Arc::new(cloned), user_db.1)));
            self.stamp_handle(to)
        }
        .await;

        match copied.map(|()| commit()) {
            Ok(commit) => match commit.await {
                Ok(()) => {
                    self.end(id);
                    Ok(())
                }
                Err(e) => {
                    self.slots().remove(to);
                    Err(self.abort(id, &record, e).await)
                }
            },
            Err(e) => {
                self.slots().remove(to);
                Err(self.abort(id, &record, e).await)
            }
        }
    }

    pub(crate) async fn delete_db(
        &self,
        name: &DbName,
        commit: impl AsyncFnOnce() -> ServerResult,
    ) -> ServerResult {
        let paths = self.paths(name);
        let mut record = Record::new(vec![name.clone()], false, Commit::Deleted(name.clone()))
            .finish(vec![paths.removals()]);
        let id = self.begin(&record)?;

        if let Err(e) = commit().await {
            return Err(self.abort(id, &record, e).await);
        }

        self.slots().remove(name);
        let finished = match self.drop_owned(name, false) {
            Ok(()) => self.finish(id, &mut record).await,
            Err(e) => {
                self.release(id);
                Err(e)
            }
        };
        if let Err(e) = finished {
            crate::warn!(
                "The files of the deleted '{}/{}' could not be removed, /admin/optimize retries: {}",
                name.owner,
                name.db,
                e.description
            );
        }
        Ok(())
    }

    pub(crate) async fn delete_user_dbs(
        &self,
        user: &str,
        dbs: &[DbName],
        commit: impl AsyncFnOnce() -> ServerResult,
    ) -> ServerResult {
        let mut record = Record::new(dbs.to_vec(), false, Commit::UserDeleted(user.to_string()))
            .finish(vec![vec![Step::Remove(text(&self.data_dir().join(user)))]]);
        let id = self.begin(&record)?;

        if let Err(e) = commit().await {
            return Err(self.abort(id, &record, e).await);
        }

        let mut dropped = Ok(());
        for name in dbs {
            self.slots().remove(name);
            dropped = dropped.and_then(|()| self.drop_owned(name, false));
        }
        let finished = match dropped {
            Ok(()) => self.finish(id, &mut record).await,
            Err(e) => {
                self.release(id);
                Err(e)
            }
        };
        if let Err(e) = finished {
            crate::warn!(
                "The files of the deleted user '{user}' could not be removed, /admin/optimize retries: {}",
                e.description
            );
        }
        Ok(())
    }

    pub(crate) async fn remove_db(&self, name: &DbName) -> ServerResult {
        match self.slots().remove(name) {
            Some(_) => Ok(()),
            None => Err(ServerError::new(
                StatusCode::NOT_FOUND,
                &format!("db not found - cannot remove '{}/{}'", name.owner, name.db),
            )),
        }
    }

    pub(crate) async fn rename_db(
        &self,
        from: &DbName,
        to: &DbName,
        commit: impl AsyncFnOnce() -> ServerResult,
    ) -> ServerResult {
        validate_db_name(to)?;
        self.settle(std::slice::from_ref(to)).await?;
        let source = self.paths(from);
        let target = self.paths(to);
        if self.fs().exists(&target.main).map_err(invalid_target)? {
            return Err(ErrorCode::DbExists.into());
        }
        if to.owner != from.owner {
            self.fs()
                .create_dir_all(self.data_dir().join(&to.owner))
                .map_err(invalid_target)?;
        }
        let user_db = self.handle(from)?;
        self.migrate_audit(&source)?;

        let moves = [
            (&source.backup, &target.backup),
            (&source.backup_audit, &target.backup_audit),
            (&source.audit, &target.audit),
        ];
        let mut undo = vec![
            Step::Move(text(&target.main), text(&source.main)),
            Step::Move(text(&target.wal), text(&source.wal)),
        ];
        for (from_path, to_path) in moves {
            if self.fs().exists(from_path)? {
                undo.push(Step::Move(text(to_path), text(from_path)));
            }
        }
        let record = Record::new(
            vec![from.clone(), to.clone()],
            true,
            Commit::Added(to.clone()),
        )
        .undo(undo);
        let id = self.begin(&record)?;

        let mut moved = false;
        let mut renamed = user_db.rename(&text(&target.main)).map_err(|mut e| {
            e.status = ErrorCode::DbInvalid.into();
            e
        });
        if renamed.is_ok() {
            moved = true;
            let mut slots = self.slots();
            slots.remove(from);
            slots.insert(to.clone(), Slot::Open(user_db.clone()));
            drop(slots);
            renamed = moves
                .iter()
                .try_for_each(|(from_path, to_path)| audit::rename(self.fs(), from_path, to_path))
                .and_then(|()| self.stamp_handle(to));
        }

        let result = match renamed {
            Ok(()) => commit().await,
            Err(e) => Err(e),
        };

        match result {
            Ok(()) => {
                self.end(id);
                Ok(())
            }
            Err(e) => {
                let kind = user_db.1;
                if moved {
                    self.slots().remove(to);
                    if user_db.rename(&text(&source.main)).is_ok() && kind == DbKind::Memory {
                        self.slots().insert(from.clone(), Slot::Open(user_db));
                    } else {
                        drop(user_db);
                        self.close(from, kind, "the rename could not be undone");
                    }
                }
                let error = self.abort(id, &record, e).await;
                if !self.is_open_sync(from) {
                    let _ = self.reopen(from);
                }
                Err(error)
            }
        }
    }

    pub(crate) async fn convert_db(
        &self,
        name: &DbName,
        from: DbKind,
        to: DbKind,
        commit: impl AsyncFnOnce() -> ServerResult,
    ) -> ServerResult {
        let user_db = self.reopen(name)?;
        let paths = self.paths(name);
        let files = vec![
            Step::Remove(text(&paths.main)),
            Step::Remove(text(&paths.wal)),
        ];
        let mut record = Record::new(
            vec![name.clone()],
            true,
            Commit::Converted(name.clone(), to),
        )
        .undo(if from == DbKind::Memory {
            files.clone()
        } else {
            vec![]
        })
        .finish(if to == DbKind::Memory {
            vec![files]
        } else {
            vec![]
        });
        let id = self.begin(&record)?;

        let kept = if from == DbKind::Memory {
            if let Err(e) = user_db.0.backup(&text(&paths.main)) {
                return Err(self.abort(id, &record, e.into()).await);
            }
            Some(user_db)
        } else {
            drop(user_db);
            self.close(name, from, "converting");
            None
        };

        let converted =
            match UserDb::new(&self.platform, &text(&paths.main), to, self.config.storage) {
                Ok(user_db) => {
                    self.slots().insert(name.clone(), Slot::Open(user_db));
                    match self.stamp_handle(name) {
                        Ok(()) => commit().await,
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            };

        match converted {
            Ok(()) => self.finish(id, &mut record).await,
            Err(e) => {
                match kept {
                    Some(user_db) => {
                        self.slots().insert(name.clone(), Slot::Open(user_db));
                    }
                    None => {
                        self.close(name, from, "converting");
                        let opened = self.open_db(name, from);
                        self.slots().insert(name.clone(), slot(name, from, opened));
                    }
                }
                Err(self.abort(id, &record, e).await)
            }
        }
    }

    pub(crate) async fn backup_db(&self, name: &DbName) -> ServerResult<u64> {
        let user_db = self.handle(name)?;
        let paths = self.paths(name);
        let mut record = Record::new(vec![name.clone()], true, Commit::Record(false));
        let id = self.begin(&record)?;
        let temp = self.staging(id).join("backup");
        let memory = user_db.1 == DbKind::Memory;
        let stamped = self
            .fs()
            .create_dir_all(self.staging(id))
            .map_err(ServerError::from)
            .and_then(|()| {
                if memory {
                    user_db.swap_stamp(self.index).map(Some)
                } else {
                    Ok(None)
                }
            });
        let stamp = match stamped {
            Ok(stamp) => stamp,
            Err(e) => return Err(self.abort(id, &record, e).await),
        };
        let restore_stamp = |error: ServerError| -> ServerError {
            if let Some(stamp) = stamp {
                let _ = user_db.set_stamp(stamp);
            }
            error
        };

        let staged = (|| -> ServerResult {
            user_db.0.backup(&text(&temp))?;
            self.fs()
                .open_write_options(&temp, OpenWriteOptions::new().write_only())?
                .sync_all()?;
            self.sync_staging(&self.staging(id))
        })();
        if let Err(e) = staged {
            let e = restore_stamp(e);
            return Err(self.abort(id, &record, e).await);
        }

        record.commit = Commit::Record(true);
        record.finish = [
            vec![
                vec![Step::Move(text(&temp), text(&paths.backup))],
                vec![Step::SyncAudit(
                    text(&paths.audit),
                    text(&paths.backup_audit),
                )],
            ],
            if memory {
                vec![]
            } else {
                self.stamp_phase(name, user_db.1)
            },
        ]
        .concat();
        if let Err(e) = self.save(id, &record) {
            let e = restore_stamp(e);
            return Err(self.abort(id, &record, e).await);
        }

        self.finish(id, &mut record).await.map_err(restore_stamp)?;
        unix_secs(self.platform.clock())
    }

    pub(crate) async fn restore_db(&self, name: &DbName, kind: DbKind) -> ServerResult {
        let paths = self.paths(name);
        if !self.fs().exists(&paths.backup)? {
            return Err(ServerError::new(StatusCode::NOT_FOUND, "backup not found"));
        }
        self.migrate_audit(&paths)?;
        let user_db = self.reopen(name)?;

        if kind == DbKind::Memory {
            drop(user_db);
            return self.load_memory_backup(name, &paths);
        }

        let mut record = Record::new(vec![name.clone()], true, Commit::Record(false));
        let id = self.begin(&record)?;
        let stage = self.staging(id);
        let staged_db = stage.join("db");
        let old = stage.join("old");
        let old_wal = stage.join(".old");

        let staged = (|| -> ServerResult {
            self.fs().create_dir_all(&stage)?;
            self.fs().copy(&paths.backup, &staged_db)?;
            self.fs()
                .open_write_options(&staged_db, OpenWriteOptions::new().write_only())?
                .sync_all()?;
            drop(UserDb::new(
                &self.platform,
                &text(&staged_db),
                kind,
                self.config.storage,
            )?);
            remove_any(self.fs(), &stage.join(".db"))?;
            self.sync_staging(&stage)
        })();
        if let Err(e) = staged {
            return Err(self.abort(id, &record, e).await);
        }

        record.commit = Commit::Record(true);
        record.undo = vec![
            Step::Move(text(&old), text(&paths.main)),
            Step::Move(text(&old_wal), text(&paths.wal)),
        ];
        record.finish = [
            vec![
                vec![
                    Step::Move(text(&paths.main), text(&old)),
                    Step::Move(text(&paths.wal), text(&old_wal)),
                ],
                vec![Step::MoveRequired(text(&staged_db), text(&paths.main))],
                vec![Step::SyncAudit(
                    text(&paths.backup_audit),
                    text(&paths.audit),
                )],
            ],
            self.stamp_phase(name, kind),
        ]
        .concat();
        if let Err(e) = self.save(id, &record) {
            return Err(self.abort(id, &record, e).await);
        }

        drop(user_db);
        self.close(name, kind, "restoring");
        if let Err(e) = self.finish(id, &mut record).await {
            if self.reopen(name).is_err() {
                self.close(name, kind, &e.description);
            }
            return Err(e);
        }
        self.reopen(name).map(drop)
    }

    pub(crate) async fn rollback_db(&self, name: &DbName, kind: DbKind) -> ServerResult<u64> {
        let paths = self.paths(name);
        if !self.fs().exists(&paths.backup)? {
            return Err(ServerError::new(StatusCode::NOT_FOUND, "backup not found"));
        }
        self.migrate_audit(&paths)?;
        let user_db = self.reopen(name)?;

        if kind == DbKind::Memory {
            drop(user_db);
            self.load_memory_backup(name, &paths)?;
            return unix_secs(self.platform.clock());
        }

        drop(UserDb::new(
            &self.platform,
            &text(&paths.backup),
            kind,
            self.config.storage,
        )?);
        let backup_wal = paths.backup.with_file_name(format!(".{}.bak", name.db));
        remove_any(self.fs(), &backup_wal)?;

        let mut record = Record::new(vec![name.clone()], true, Commit::Record(true));
        let id = self.begin(&record)?;
        let stage = self.staging(id);
        let (db, db_wal, db_audit) = (stage.join("db"), stage.join(".db"), stage.join("audit"));
        record.finish = [
            vec![
                vec![
                    Step::Move(text(&paths.main), text(&db)),
                    Step::Move(text(&paths.wal), text(&db_wal)),
                ],
                vec![Step::Move(text(&paths.backup), text(&paths.main))],
                vec![Step::Move(text(&db), text(&paths.backup))],
                vec![Step::Move(text(&paths.audit), text(&db_audit))],
                vec![Step::Move(text(&paths.backup_audit), text(&paths.audit))],
                vec![Step::Move(text(&db_audit), text(&paths.backup_audit))],
            ],
            self.stamp_phase(name, kind),
        ]
        .concat();
        if let Err(e) = self.save(id, &record) {
            return Err(self.abort(id, &record, e).await);
        }

        drop(user_db);
        self.close(name, kind, "rolling back");
        self.finish(id, &mut record).await.inspect_err(|e| {
            self.close(name, kind, &e.description);
        })?;
        self.reopen(name)
            .and_then(|_| unix_secs(self.platform.clock()))
    }

    fn load_memory_backup(&self, name: &DbName, paths: &Paths) -> ServerResult {
        let loaded = self
            .fs()
            .copy(&paths.backup, &paths.main)
            .map_err(ServerError::from)
            .and_then(|_| {
                UserDb::new(
                    &self.platform,
                    &text(&paths.main),
                    DbKind::Memory,
                    self.config.storage,
                )
            });
        remove_file_if_exists(self.fs(), &paths.main)?;
        self.slots().insert(name.clone(), Slot::Open(loaded?));
        audit::sync(self.fs(), &paths.backup_audit, &paths.audit)?;
        self.stamp_handle(name)
    }

    pub(crate) async fn clear_db(
        &self,
        name: &DbName,
        database: &mut Database,
        resource: DbResource,
    ) -> ServerResult {
        let user_db = self.handle(name)?;
        let paths = self.paths(name);
        let kind = database.db_type;
        let mut steps = vec![];
        let mut emptied = Ok(());

        if matches!(resource, DbResource::All | DbResource::Db) {
            if kind == DbKind::Memory {
                emptied = UserDb::empty(&self.platform, &text(&paths.main), self.config.storage)
                    .map(|empty| {
                        self.slots().insert(name.clone(), Slot::Open(empty));
                    });
            } else {
                steps.push(Step::Remove(text(&paths.main)));
                steps.push(Step::Remove(text(&paths.wal)));
            }
        }
        if matches!(resource, DbResource::All | DbResource::Audit) {
            steps.push(Step::Remove(text(&paths.audit)));
            steps.push(Step::RemoveFile(text(&paths.audit_legacy)));
        }
        if matches!(resource, DbResource::All | DbResource::Backup) {
            steps.push(Step::Remove(text(&paths.backup)));
            steps.push(Step::Remove(text(&paths.backup_audit)));
            steps.push(Step::RemoveFile(text(&paths.backup_audit_legacy)));
            database.backup = 0;
        }
        drop(user_db);

        if steps.is_empty() {
            return emptied.and_then(|()| self.stamp_handle(name));
        }

        let mut record = Record::new(vec![name.clone()], true, Commit::Record(true))
            .finish([vec![steps], self.stamp_phase(name, kind)].concat());
        let id = emptied.and_then(|()| self.begin(&record))?;
        if kind != DbKind::Memory && matches!(resource, DbResource::All | DbResource::Db) {
            self.close(name, kind, "clearing");
        }
        self.finish(id, &mut record).await.inspect_err(|e| {
            if !self.is_open_sync(name) {
                self.close(name, kind, &e.description);
            }
        })?;
        self.reopen(name).map(drop)
    }

    pub(crate) async fn audit_trim(&self, name: &DbName, first_day: u64) -> ServerResult {
        let kind = self.handle(name)?.1;
        let paths = self.paths(name);
        let mut record = Record::new(vec![name.clone()], true, Commit::Record(true)).finish(
            [
                vec![
                    vec![Step::TrimAudit(text(&paths.audit), first_day)],
                    vec![Step::TrimAudit(text(&paths.backup_audit), first_day)],
                ],
                self.stamp_phase(name, kind),
            ]
            .concat(),
        );
        let id = self.begin(&record)?;
        self.finish(id, &mut record).await
    }

    pub(crate) async fn exec_mut(
        &self,
        name: &DbName,
        username: &str,
        queries: Queries,
    ) -> ServerResult<Vec<QueryResult>> {
        let (r, audit) = self.handle(name)?.exec_mut(
            queries,
            username,
            now_secs(self.platform.clock()),
            self.index,
        )?;

        if !audit.is_empty()
            && let Err(e) = audit::append(self.fs(), &self.paths(name).audit, &audit)
        {
            self.lost_audit_entries
                .fetch_add(audit.len() as u64, Ordering::Relaxed);
            crate::warn!(
                "Failed to write the audit of '{}/{}', {} entries lost: {}",
                name.owner,
                name.db,
                audit.len(),
                e.description
            );
        }

        Ok(r)
    }

    pub(crate) async fn optimize_db(&self, name: &DbName) -> ServerResult {
        let user_db = self.handle(name)?;
        if let Err(e) = user_db.optimize_storage() {
            return Err(self.faulted(name, user_db, e));
        }
        self.stamp_handle(name)
    }

    fn is_open_sync(&self, name: &DbName) -> bool {
        matches!(self.slots().get(name), Some(Slot::Open(_)))
    }
}

pub(crate) fn write_all(names: &[DbName]) -> LockSet {
    names
        .iter()
        .fold(LockSet::new(), |set, name| set.write(name, &ALL))
}

fn file_hash(fs: &impl Fs, path: &Path) -> ServerResult<Option<u64>> {
    let mut file = fs.open_read(path)?;
    let mut chunk = Vec::with_capacity(HASH_CHUNK);
    let mut hashes = vec![];
    loop {
        chunk.clear();
        (&mut file)
            .take(HASH_CHUNK as u64)
            .read_to_end(&mut chunk)?;
        if chunk.is_empty() {
            return Ok((!hashes.is_empty()).then(|| hashes.stable_hash()));
        }
        hashes.push(chunk.stable_hash());
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn remove_synced(fs: &impl Fs, path: &Path) -> ServerResult {
    remove_any(fs, path)?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if fs.exists(parent)? {
        sync_parents(fs, &[path])?;
    }
    Ok(())
}

fn is_file(fs: &impl Fs, path: &Path) -> ServerResult<bool> {
    match fs.symlink_metadata(path) {
        Ok(metadata) => Ok(!metadata.file_type.is_dir()),
        Err(e) if is_not_found(&e) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn slot<P: ServerPlatform>(
    name: &DbName,
    kind: DbKind,
    opened: ServerResult<UserDb<P>>,
) -> Slot<P> {
    slot_result(name, kind, opened).0
}

fn slot_result<P: ServerPlatform>(
    name: &DbName,
    kind: DbKind,
    opened: ServerResult<UserDb<P>>,
) -> (Slot<P>, ServerResult<UserDb<P>>) {
    match opened {
        Ok(user_db) => (Slot::Open(user_db.clone()), Ok(user_db)),
        Err(e) => {
            crate::warn!(
                "'{}/{}' is unavailable: {}",
                name.owner,
                name.db,
                e.description
            );
            (Slot::Unavailable(kind, e.description.clone()), Err(e))
        }
    }
}

fn db_invalid(mut e: ServerError) -> ServerError {
    e.status = ErrorCode::DbInvalid.into();
    e.description = format!("{}: {}", ErrorCode::DbInvalid.as_str(), e.description);
    e
}

fn invalid_target(error: agplatform::Error) -> ServerError {
    if error.source_as::<std::io::Error>().is_some_and(|source| {
        matches!(
            source.kind(),
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotADirectory
        )
    }) {
        ServerError::new(ErrorCode::DbInvalid.into(), &error.to_string())
    } else {
        error.into()
    }
}

fn db_not_found(name: &DbName) -> ServerError {
    ServerError::new(
        StatusCode::NOT_FOUND,
        &format!("db not found: {}/{}", name.owner, name.db),
    )
}

const AUDIT_DIR: &str = "audit";
const BACKUP_DIR: &str = "backups";

pub(crate) fn db_backup_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    Paths::new(&DbName::new(owner, db), Path::new(&config.data_dir)).backup
}

pub(crate) fn db_backup_audit_dir(owner: &str, db: &str, config: &Config) -> PathBuf {
    Paths::new(&DbName::new(owner, db), Path::new(&config.data_dir)).backup_audit
}

pub(crate) fn db_audit_dir(owner: &str, db: &str, config: &Config) -> PathBuf {
    Paths::new(&DbName::new(owner, db), Path::new(&config.data_dir)).audit
}

pub(crate) fn db_file(owner: &str, db: &str, config: &Config) -> PathBuf {
    Paths::new(&DbName::new(owner, db), Path::new(&config.data_dir)).main
}

fn validate_db_name(name: &DbName) -> ServerResult {
    if is_own_file_name(&name.owner, &RESERVED_USERNAMES)
        && is_own_file_name(&name.db, &[AUDIT_DIR, BACKUP_DIR])
    {
        Ok(())
    } else {
        Err(ServerError::new(
            ErrorCode::DbInvalid.into(),
            &format!(
                "{}: '{}/{}' must not start with '.', contain '/', '\\', ':' or NUL, or be a server file name",
                ErrorCode::DbInvalid.as_str(),
                name.owner.escape_default(),
                name.db.escape_default()
            ),
        ))
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::action::ClusterAction;
    use crate::action::db_add::DbAdd;
    use crate::action::db_backup::DbBackup;
    use crate::action::db_exec::DbExec;
    use crate::action::user_add::UserAdd;
    use crate::server_state::ServerState;
    use agdb::QueryBuilder;
    use agplatform::TestFs;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;

    pub(crate) fn leave_free(state: &ServerState<TestPlatform>, free: u64) {
        let fs = &state.platform.fs;
        fs.set_capacity(Some(u64::MAX - 1));
        let used = u64::MAX - 1 - fs.available_space(&state.config.data_dir).unwrap();
        fs.set_capacity(Some(used + free));
        state.platform.clock().advance(FREE_SPACE_TTL);
    }

    pub(crate) const FS_OPS: [FsOp; 13] = [
        FsOp::Open,
        FsOp::Read,
        FsOp::Write,
        FsOp::SetLen,
        FsOp::SyncAll,
        FsOp::SyncData,
        FsOp::SyncDir,
        FsOp::Metadata,
        FsOp::ReadDir,
        FsOp::ReadDirEntry,
        FsOp::CreateDir,
        FsOp::Remove,
        FsOp::Rename,
    ];

    pub(crate) fn name() -> DbName {
        DbName::new("alice", "db")
    }

    pub(crate) async fn sweep<T>(
        fs: &TestFs,
        path: &str,
        mut operation: impl AsyncFnMut() -> ServerResult<T>,
        mut check: impl AsyncFnMut(),
    ) -> usize {
        let mut failed = 0;
        for op in FS_OPS {
            for before in 0..1000 {
                fs.set_io_errors(
                    op,
                    path,
                    (0..before)
                        .map(|_| None)
                        .chain([Some(std::io::ErrorKind::Other)]),
                );
                let result = operation().await;
                fs.clear_faults();
                if result.is_ok() {
                    break;
                }
                assert!(before < 999, "{op:?} never passes");
                failed += 1;
                check().await;
            }
        }
        failed
    }

    pub(crate) async fn run(
        state: &ServerState<TestPlatform>,
        index: u64,
        action: impl Into<ClusterAction>,
    ) -> ServerResult {
        action
            .into()
            .exec_locked(index, state.server_db.clone(), state.db_files.clone())
            .await
            .map(|_| ())
    }

    pub(crate) fn insert(nodes: u64) -> DbExec {
        DbExec {
            user: "alice".to_string(),
            owner: "alice".to_string(),
            db: "db".to_string(),
            queries: Queries(vec![
                QueryBuilder::insert().nodes().count(nodes).query().into(),
            ]),
        }
    }

    pub(crate) async fn with_alice() -> ServerState<TestPlatform> {
        let state = crate::server_state::test_state().await;
        let user = UserAdd {
            user: "alice".to_string(),
            password: vec![1],
            salt: vec![2],
        };
        run(&state, 1, user).await.unwrap();
        state
    }

    pub(crate) async fn seeded(kind: DbKind) -> ServerState<TestPlatform> {
        let state = with_alice().await;
        let add = DbAdd {
            owner: "alice".to_string(),
            db: "db".to_string(),
            db_type: kind,
            files: None,
        };
        run(&state, 2, add).await.unwrap();
        run(&state, 2, insert(2)).await.unwrap();
        let backup = DbBackup {
            owner: "alice".to_string(),
            db: "db".to_string(),
        };
        run(&state, 3, backup).await.unwrap();
        state
    }

    pub(crate) async fn held(state: &ServerState<TestPlatform>) -> Held<TestPlatform> {
        state.db_files.acquire(write_all(&[name()])).await
    }

    pub(crate) async fn nodes(state: &ServerState<TestPlatform>) -> u64 {
        state
            .db_files
            .exec(
                "alice",
                "db",
                Queries(vec![QueryBuilder::select().node_count().query().into()]),
            )
            .await
            .unwrap()[0]
            .result as u64
    }

    pub(crate) async fn add_files<P: ServerPlatform>(
        files: &DbFiles<P>,
        index: u64,
        name: &DbName,
        kind: DbKind,
    ) {
        let held = files.acquire(write_all(std::slice::from_ref(name))).await;
        let hash = held.settled_files_hash(name, kind).await.unwrap();
        held.at(index)
            .add_db(name, kind, hash, async |_| Ok(()))
            .await
            .unwrap();
    }

    pub(crate) fn corrupt_journal<P: ServerPlatform>(files: &DbFiles<P>) -> u64 {
        files
            .journal
            .db
            .exec_mut(
                QueryBuilder::insert()
                    .nodes()
                    .values([[("record", 1).into()]])
                    .query(),
            )
            .unwrap()
            .elements[0]
            .id
            .0 as u64
    }

    pub(crate) fn leave_pending<P: ServerPlatform>(files: &DbFiles<P>, staged: Staged) {
        files.release(staged.id);
    }

    pub(crate) fn pending_records<P: ServerPlatform>(files: &DbFiles<P>) -> Vec<(u64, Record)> {
        files.journal.pending().unwrap()
    }

    pub(crate) fn repair_journal<P: ServerPlatform>(files: &DbFiles<P>, id: u64) {
        files.journal.end(id).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::action::db_add::DbAdd;
    use crate::action::db_convert::DbConvert;
    use crate::action::db_copy::DbCopy;
    use crate::action::db_delete::DbDelete;
    use crate::action::db_rename::DbRename;
    use crate::action::user_add::UserAdd;
    use crate::action::user_delete::UserDelete;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use crate::server_state::test_state_with;
    use crate::utilities::until;
    use crate::utilities::without_blocking_workers;
    use agdb::QueryBuilder;
    use agdb::StorageConfig;
    use agdb_api::config_impl::ConfigImpl;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use std::io::ErrorKind;

    const LEGACY_AUDIT: &str = "/data/alice/audit/db.log";

    async fn reopened(state: &ServerState<TestPlatform>) -> ServerResult<DbFiles<TestPlatform>> {
        state.platform.fs.create_dir_all("/copy").unwrap();
        state
            .db_files
            .journal
            .db
            .backup(&format!("/copy/{JOURNAL_FILE}"))
            .unwrap();
        let config = Arc::new(ConfigImpl {
            data_dir: "/copy".to_string(),
            ..crate::config::default_config()
        });
        new(state.platform.clone(), config, &state.server_db).await
    }

    async fn pending_delete(state: &ServerState<TestPlatform>) {
        state
            .platform
            .fs
            .set_io_error(FsOp::Remove, "/data/alice/db", ErrorKind::PermissionDenied);
        let delete = DbDelete {
            owner: "alice".to_string(),
            db: "db".to_string(),
        };
        run(state, 4, delete).await.unwrap();
        assert_eq!(pending_records(&state.db_files).len(), 1);
    }

    fn own_record(files: &DbFiles<TestPlatform>, undo: Vec<Step>) -> u64 {
        let record = Record::new(vec![name()], true, Commit::Record(false)).undo(undo);
        let id = files.begin(&record).unwrap();
        files.release(id);
        id
    }

    fn legacy_audit(state: &ServerState<TestPlatform>) {
        let fs = &state.platform.fs;
        fs.create_dir_all("/data/alice/audit").unwrap();
        fs.write(LEGACY_AUDIT, "[]").unwrap();
        fs.set_io_error(FsOp::Rename, LEGACY_AUDIT, ErrorKind::Other);
    }

    fn unremovable(state: &ServerState<TestPlatform>) -> Vec<Step> {
        let fs = &state.platform.fs;
        fs.create_dir_all("/data/alice").unwrap();
        fs.write("/data/alice/x", "x").unwrap();
        fs.set_io_error(FsOp::Remove, "/data/alice/x", ErrorKind::PermissionDenied);
        vec![Step::Remove("/data/alice/x".to_string())]
    }

    fn corrupt_catalog(state: &ServerState<TestPlatform>) {
        let db = &state.server_db.db;
        let ids = db
            .exec_mut(QueryBuilder::insert().nodes().count(1).query())
            .unwrap();
        db.exec_mut(QueryBuilder::insert().edges().from("dbs").to(ids).query())
            .unwrap();
    }

    mod new {
        use super::*;

        #[tokio::test]
        async fn new_with_failed_file_operations_should_fail() {
            // GIVEN
            let state = test_state().await;
            let config = Arc::new(ConfigImpl {
                data_dir: "/other".to_string(),
                ..crate::config::default_config()
            });

            for (op, path) in [
                (FsOp::CreateDir, "/other"),
                (FsOp::Open, "/other/agdb_server.journal"),
            ] {
                state.platform.fs.set_io_error(op, path, ErrorKind::Other);

                // WHEN
                let files = new(state.platform.clone(), config.clone(), &state.server_db).await;

                // THEN
                state.platform.fs.clear_faults();
                assert!(files.is_err(), "{op:?}");
            }
        }

        #[tokio::test]
        async fn new_with_an_unreadable_journal_should_fail() {
            // GIVEN
            let state = test_state().await;
            corrupt_journal(&state.db_files);

            // WHEN
            let files = reopened(&state).await;

            // THEN
            assert_eq!(
                files.err().unwrap().description,
                "storage error: invalid journal record"
            );
        }

        #[tokio::test]
        async fn new_with_a_corrupt_catalog_should_fail() {
            // GIVEN
            let state = test_state().await;
            corrupt_catalog(&state);

            // WHEN
            let files = reopened(&state).await;

            // THEN
            assert!(files.is_err());
        }

        #[tokio::test]
        async fn new_with_a_recoverable_record_should_resolve_it() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            pending_delete(&state).await;
            state.platform.fs.clear_faults();

            // WHEN
            let files = reopened(&state).await.unwrap();

            // THEN
            assert!(pending_records(&files).is_empty());
            assert!(!state.platform.fs.exists("/data/alice/db").unwrap());
        }

        #[tokio::test]
        async fn new_with_an_unrecoverable_record_should_keep_it_pending() {
            // GIVEN
            let state = seeded(DbKind::File).await;
            pending_delete(&state).await;

            // WHEN
            let files = reopened(&state).await.unwrap();

            // THEN
            assert_eq!(pending_records(&files).len(), 1);
            state.platform.fs.clear_faults();
            files.retry_pending().await.unwrap();
            assert!(pending_records(&files).is_empty());
        }
    }

    mod db_files {
        use super::*;

        mod audit_copy_size {
            use super::*;

            #[tokio::test]
            async fn audit_copy_size_should_count_the_days_each_copy_copies() {
                // GIVEN
                let state = seeded(DbKind::Mapped).await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/audit/db").unwrap();
                fs.write("/data/alice/audit/db/2026-12-01.log", [b'a'; 100])
                    .unwrap();
                fs.create_dir_all("/data/alice/backups/db.audit").unwrap();
                fs.write("/data/alice/backups/db.audit/2026-11-30.log", [b'b'; 10])
                    .unwrap();
                let size = async |copy| {
                    state
                        .db_files
                        .audit_copy_size("alice", "db", copy)
                        .await
                        .unwrap()
                };

                // WHEN
                let backup = size(AuditCopy::Backup).await;
                let restore = size(AuditCopy::Restore).await;
                let copy = size(AuditCopy::To(DbName::new("alice", "copy"))).await;

                // THEN
                let audit: u64 = fs
                    .read_dir("/data/alice/audit/db")
                    .unwrap()
                    .map(|entry| fs.metadata(entry.unwrap().path()).unwrap().len)
                    .sum();
                assert_eq!((backup, restore, copy), (100, 10, audit));
                assert!(audit > 100);
            }
        }

        mod files_hash {
            use super::*;

            async fn hash_of(files: &[(&str, &[u8])], kind: DbKind) -> Option<u64> {
                let state = with_alice().await;
                state
                    .platform
                    .fs
                    .create_dir_all("/data/alice/backups")
                    .unwrap();
                for (path, bytes) in files {
                    state.platform.fs.write(path, bytes).unwrap();
                }
                state.db_files.files_hash(&name(), kind).unwrap()
            }

            #[tokio::test]
            async fn files_hash_should_follow_the_main_file_and_the_wal() {
                // GIVEN
                let main = "/data/alice/db";
                let wal = "/data/alice/.db";
                let chunk = vec![1; HASH_CHUNK];
                let longer = [chunk.clone(), vec![2]].concat();
                let other_end = [chunk, vec![3]].concat();

                // WHEN
                let none = hash_of(&[], DbKind::File).await;
                let empty = hash_of(&[(main, b""), (wal, b"")], DbKind::File).await;
                let a = hash_of(&[(main, b"a")], DbKind::File).await;
                let a_with_an_empty_wal = hash_of(&[(main, b"a"), (wal, b"")], DbKind::File).await;
                let a_in_memory = hash_of(&[(main, b"a")], DbKind::Memory).await;
                let a_with_a_wal = hash_of(&[(main, b"a"), (wal, b"w")], DbKind::File).await;
                let b = hash_of(&[(main, b"b")], DbKind::File).await;
                let long = hash_of(&[(main, &longer)], DbKind::File).await;
                let long_other_end = hash_of(&[(main, &other_end)], DbKind::File).await;

                // THEN
                assert_eq!((none, empty), (None, None));
                assert!(a.is_some());
                assert_eq!(a_with_an_empty_wal, a);
                assert_eq!(a_in_memory, a);
                assert_ne!(a_with_a_wal, a);
                assert_ne!(b, a);
                assert!(long.is_some());
                assert_ne!(long, long_other_end);
            }

            #[tokio::test]
            async fn files_hash_of_a_memory_db_without_a_main_file_should_hash_its_backup() {
                // GIVEN
                let backup = "/data/alice/backups/db.bak";

                // WHEN
                let memory = hash_of(&[(backup, b"bak")], DbKind::Memory).await;
                let file = hash_of(&[(backup, b"bak")], DbKind::File).await;
                let other = hash_of(&[(backup, b"other")], DbKind::Memory).await;

                // THEN
                assert!(memory.is_some());
                assert_eq!(file, None);
                assert_ne!(other, memory);
            }

            #[tokio::test]
            async fn files_hash_with_failed_io_should_report_it() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/backups").unwrap();
                fs.write("/data/alice/backups/db.bak", "bak").unwrap();
                let expected = state.db_files.files_hash(&name(), DbKind::Memory).unwrap();

                // WHEN
                let failed = crate::db_files::testing::sweep(
                    fs,
                    "/data/alice",
                    async || state.db_files.files_hash(&name(), DbKind::Memory),
                    async || {},
                )
                .await;

                // THEN
                assert!(failed > 0);
                assert!(expected.is_some());
                assert_eq!(
                    state.db_files.files_hash(&name(), DbKind::Memory).unwrap(),
                    expected
                );
            }
        }

        mod set_db_stamp {
            use super::*;

            #[tokio::test]
            async fn set_db_stamp_of_a_missing_db_should_fail() {
                // GIVEN
                let state = test_state().await;

                // WHEN
                let stamped = state.db_files.set_db_stamp(&name(), 1).await;

                // THEN
                assert_eq!(stamped.unwrap_err().status, StatusCode::NOT_FOUND);
            }
        }

        mod preflight {
            use super::*;

            #[tokio::test]
            async fn preflight_with_an_unreadable_free_space_should_let_the_write_through() {
                // GIVEN
                let state = test_state().await;
                state.platform.fs.set_capacity(Some(0));
                let data_dir = state.db_files.data_dir().to_path_buf();
                state
                    .platform
                    .fs
                    .set_io_error(FsOp::Metadata, &data_dir, ErrorKind::Other);

                // WHEN
                let preflight = state.db_files.preflight(1).await;

                // THEN
                assert!(preflight.is_ok());
            }

            #[tokio::test]
            async fn preflight_should_reuse_the_free_space_for_its_ttl() {
                // GIVEN
                let state = test_state().await;
                state.db_files.preflight(1).await.unwrap();
                state.platform.fs.set_capacity(Some(0));

                // WHEN
                let cached = state.db_files.preflight(1).await;
                state.platform.clock().advance(FREE_SPACE_TTL);
                let read = state.db_files.preflight(1).await;

                // THEN
                assert!(cached.is_ok());
                assert_eq!(read.unwrap_err().status, StatusCode::INSUFFICIENT_STORAGE);
            }

            #[tokio::test]
            async fn preflight_during_a_hung_read_should_use_the_last_free_space() {
                // GIVEN
                let state = test_state().await;
                state.db_files.preflight(1).await.unwrap();
                state.platform.clock().advance(FREE_SPACE_TTL);
                let data_dir = state.db_files.data_dir().to_path_buf();
                let gate = state.platform.fs.set_pending(FsOp::Metadata, &data_dir);
                let files = state.db_files.clone();
                let hung = tokio::spawn(async move { files.preflight(1).await });
                until(async || state.db_files.free_space.reading.load(Ordering::Acquire)).await;

                // WHEN
                let during = state.db_files.preflight(1).await;
                while !hung.is_finished() {
                    state.platform.clock().advance(FREE_SPACE_WAIT);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                state.platform.fs.set_capacity(Some(0));
                gate.release();
                until(async || !state.db_files.free_space.reading.load(Ordering::Acquire)).await;

                // THEN
                assert!(during.is_ok());
                assert!(hung.await.unwrap().is_ok());
                assert_eq!(
                    state.db_files.preflight(1).await.unwrap_err().status,
                    StatusCode::INSUFFICIENT_STORAGE
                );
            }
        }

        mod audit {
            use super::*;

            #[tokio::test]
            async fn audit_without_blocking_workers_should_be_unavailable() {
                // GIVEN
                let state = seeded(DbKind::File).await;

                // WHEN
                let audit = without_blocking_workers(state.db_files.audit("alice", "db")).await;

                // THEN
                assert_eq!(audit.unwrap_err().status, StatusCode::SERVICE_UNAVAILABLE);
            }
        }

        mod reload {
            use super::*;

            #[tokio::test]
            async fn reload_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                corrupt_journal(&state.db_files);

                // WHEN
                let reloaded = state.db_files.reload().await;

                // THEN
                assert!(reloaded.is_err());
                assert!(state.db_files.is_open(&name()).await);
            }
        }

        mod retry_pending {
            use super::*;

            #[tokio::test]
            async fn retry_pending_should_skip_the_active_records() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let staged = state.db_files.stage(vec![name()]).await.unwrap();

                // WHEN
                state.db_files.retry_pending().await.unwrap();

                // THEN
                assert_eq!(pending_records(&state.db_files).len(), 1);
                let _ = state.db_files.discard(staged, "done".into()).await;
                assert!(pending_records(&state.db_files).is_empty());
            }

            #[tokio::test]
            async fn retry_pending_with_failed_file_operations_should_keep_the_records_pending() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                pending_delete(&state).await;

                // WHEN
                state.db_files.retry_pending().await.unwrap();

                // THEN
                assert_eq!(pending_records(&state.db_files).len(), 1);
                state.platform.fs.clear_faults();
                state.db_files.retry_pending().await.unwrap();
                assert!(pending_records(&state.db_files).is_empty());
            }

            #[tokio::test]
            async fn retry_pending_of_an_unopenable_db_should_keep_it_unavailable() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.db_files.close(&name(), DbKind::File, "closed");
                state
                    .platform
                    .fs
                    .set_io_error(FsOp::Open, "/data/alice/db", ErrorKind::Other);

                // WHEN
                state.db_files.retry_pending().await.unwrap();

                // THEN
                assert!(!state.db_files.is_open(&name()).await);
                state.platform.fs.clear_faults();
                state.db_files.retry_pending().await.unwrap();
                assert!(state.db_files.is_open(&name()).await);
            }
        }

        mod stage {
            use super::*;

            #[tokio::test]
            async fn stage_with_a_failed_journal_should_fail() {
                // GIVEN
                let state = test_state().await;
                state.platform.fs.set_io_error(
                    FsOp::Write,
                    "/data/agdb_server.journal",
                    ErrorKind::Other,
                );

                // WHEN
                let staged = state.db_files.stage(vec![name()]).await;

                // THEN
                assert!(staged.is_err());
            }
        }

        mod open_db {
            use super::*;

            #[tokio::test]
            async fn open_db_of_a_memory_db_with_failed_file_operations_should_fail() {
                // GIVEN
                let state = seeded(DbKind::Memory).await;
                legacy_audit(&state);
                let faults = [
                    (FsOp::Rename, LEGACY_AUDIT),
                    (FsOp::Metadata, "/data/alice/db"),
                    (FsOp::Metadata, "/data/alice/backups/db.bak"),
                    (FsOp::Open, "/data/alice/backups/db.bak"),
                ];

                for (op, path) in faults {
                    state.platform.fs.set_io_error(op, path, ErrorKind::Other);

                    // WHEN
                    let opened = state.db_files.open_db(&name(), DbKind::Memory);

                    // THEN
                    state.platform.fs.clear_faults();
                    assert!(opened.is_err(), "{op:?} {path}");
                }
            }
        }

        mod reopen {
            use super::*;

            #[tokio::test]
            async fn reopen_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.db_files.close(&name(), DbKind::File, "closed");
                corrupt_journal(&state.db_files);

                // WHEN
                let reopened = state.db_files.reopen(&name());

                // THEN
                assert!(reopened.is_err());
                assert!(!state.db_files.is_open(&name()).await);
            }
        }

        mod stamp_handle {
            use super::*;

            #[tokio::test]
            async fn stamp_handle_of_a_missing_db_should_fail() {
                // GIVEN
                let state = test_state().await;

                // WHEN
                let stamped = state.db_files.at(5).stamp_handle(&name());

                // THEN
                assert_eq!(stamped.unwrap_err().status, StatusCode::NOT_FOUND);
            }
        }

        mod resolve {
            use super::*;

            #[tokio::test]
            async fn resolve_with_an_unreadable_catalog_should_keep_the_record_pending() {
                // GIVEN
                let state = with_alice().await;
                corrupt_catalog(&state);
                let commits = [
                    Commit::Added(name()),
                    Commit::Deleted(name()),
                    Commit::Converted(name(), DbKind::File),
                ];

                for commit in commits {
                    let mut record = Record::new(vec![name()], false, commit);
                    let id = state.db_files.begin(&record).unwrap();
                    state.db_files.release(id);

                    // WHEN
                    let resolved = state.db_files.resolve(id, &mut record).await;

                    // THEN
                    assert!(resolved.is_err(), "{record:?}");
                    assert!(!state.db_files.actives().contains(&id));
                    repair_journal(&state.db_files, id);
                }
            }
        }

        mod run {
            use super::*;

            #[tokio::test]
            async fn run_move_file_and_remove_file_should_handle_only_files() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/audit/db").unwrap();
                fs.write(LEGACY_AUDIT, "[]").unwrap();
                let files = &state.db_files;

                // WHEN
                files
                    .run(&Step::MoveFile(LEGACY_AUDIT.into(), "/data/alice/a".into()))
                    .await
                    .unwrap();
                files
                    .run(&Step::MoveFile(
                        "/data/alice/audit/db".into(),
                        "/data/b".into(),
                    ))
                    .await
                    .unwrap();
                files
                    .run(&Step::RemoveFile("/data/alice/audit/db".into()))
                    .await
                    .unwrap();

                // THEN
                assert!(!fs.exists(LEGACY_AUDIT).unwrap());
                assert_eq!(fs.read("/data/alice/a").unwrap(), b"[]");
                assert!(!fs.exists("/data/b").unwrap());
                assert!(fs.exists("/data/alice/audit/db").unwrap());

                // AND
                files
                    .run(&Step::RemoveFile("/data/alice/a".into()))
                    .await
                    .unwrap();
                assert!(!fs.exists("/data/alice/a").unwrap());
            }

            #[tokio::test]
            async fn run_move_file_and_remove_file_with_failed_file_operations_should_fail() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice").unwrap();
                fs.write("/data/alice/a", "a").unwrap();
                fs.write("/data/alice/b", "b").unwrap();
                let cases = [
                    (
                        FsOp::Remove,
                        "/data/alice/b",
                        Step::MoveFile("/data/alice/a".into(), "/data/alice/b".into()),
                    ),
                    (
                        FsOp::Rename,
                        "/data/alice/a",
                        Step::MoveFile("/data/alice/a".into(), "/data/alice/b".into()),
                    ),
                    (
                        FsOp::Metadata,
                        "/data/alice/a",
                        Step::RemoveFile("/data/alice/a".into()),
                    ),
                    (
                        FsOp::Remove,
                        "/data/alice/a",
                        Step::RemoveFile("/data/alice/a".into()),
                    ),
                ];

                for (op, path, step) in cases {
                    fs.set_io_error(op, path, ErrorKind::Other);

                    // WHEN
                    let ran = state.db_files.run(&step).await;

                    // THEN
                    fs.clear_faults();
                    assert!(ran.is_err(), "{op:?} {step:?}");
                    assert_eq!(fs.read("/data/alice/a").unwrap(), b"a");
                }
            }
        }

        mod stamp_db {
            use super::*;

            #[tokio::test]
            async fn stamp_db_of_a_closed_memory_db_should_keep_it_closed() {
                // GIVEN
                let state = seeded(DbKind::Memory).await;
                state.db_files.close(&name(), DbKind::Memory, "closed");

                // WHEN
                state.db_files.stamp_db(&name(), DbKind::Memory, 9).unwrap();

                // THEN
                assert!(!state.db_files.is_open(&name()).await);
            }
        }

        mod settle {
            use super::*;

            #[tokio::test]
            async fn settle_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = test_state().await;
                corrupt_journal(&state.db_files);

                // WHEN
                let settled = state.db_files.settle(&[name()]).await;

                // THEN
                assert!(settled.is_err());
            }

            #[tokio::test]
            async fn settle_should_keep_the_records_of_other_dbs() {
                // GIVEN
                let state = with_alice().await;
                own_record(&state.db_files, vec![]);

                // WHEN
                state
                    .db_files
                    .settle(&[DbName::new("alice", "other")])
                    .await
                    .unwrap();

                // THEN
                assert_eq!(pending_records(&state.db_files).len(), 1);
            }

            #[tokio::test]
            async fn settle_of_a_recoverable_record_should_resolve_it() {
                // GIVEN
                let state = with_alice().await;
                own_record(&state.db_files, vec![]);

                // WHEN
                state.db_files.settle(&[name()]).await.unwrap();

                // THEN
                assert!(pending_records(&state.db_files).is_empty());
            }

            #[tokio::test]
            async fn settle_of_an_unrecoverable_record_should_take_its_files_over() {
                // GIVEN
                let state = with_alice().await;
                let undo = unremovable(&state);
                own_record(&state.db_files, undo);

                // WHEN
                state.db_files.settle(&[name()]).await.unwrap();

                // THEN
                assert!(pending_records(&state.db_files).is_empty());
                assert!(state.platform.fs.exists("/data/alice/x").unwrap());
            }
        }
    }

    mod held {
        use super::*;

        mod optimize_db {
            use super::*;

            #[tokio::test]
            async fn optimize_db_of_a_memory_db_over_its_memory_limit_should_fail_and_keep_it_open()
            {
                // GIVEN
                let defaults = crate::config::default_config();
                let state = test_state_with(ConfigImpl {
                    data_dir: "/data".to_string(),
                    storage: StorageConfig {
                        memory_limit: Some(2000),
                        ..defaults.storage
                    },
                    ..defaults
                })
                .await;
                let user = UserAdd {
                    user: "alice".to_string(),
                    password: vec![1],
                    salt: vec![2],
                };
                run(&state, 1, user).await.unwrap();
                add_files(&state.db_files, 2, &name(), DbKind::Memory).await;

                // WHEN
                let optimized = held(&state).await.optimize_db(&name()).await;

                // THEN
                assert!(optimized.is_err());
                assert!(state.db_files.is_open(&name()).await);
            }
        }

        mod exec_mut {
            use super::*;

            #[tokio::test]
            async fn exec_mut_of_a_missing_db_should_fail() {
                // GIVEN
                let state = test_state().await;

                // WHEN
                let executed = held(&state)
                    .await
                    .exec_mut(&name(), "alice", insert(1).queries)
                    .await;

                // THEN
                assert_eq!(executed.unwrap_err().status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn exec_mut_with_a_failed_audit_should_keep_the_result() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state
                    .platform
                    .fs
                    .set_io_error(FsOp::Open, "/data/alice/audit", ErrorKind::Other);

                // WHEN
                let executed = held(&state)
                    .await
                    .exec_mut(&name(), "alice", insert(3).queries)
                    .await;

                // THEN
                state.platform.fs.clear_faults();
                assert_eq!(executed.unwrap()[0].result, 3);
                assert_eq!(nodes(&state).await, 5);
            }
        }

        mod retry {
            use super::*;

            #[tokio::test]
            async fn retry_of_an_ended_record_should_do_nothing() {
                // GIVEN
                let state = seeded(DbKind::File).await;

                // WHEN
                let retried = held(&state).await.retry(1000).await;

                // THEN
                retried.unwrap();
                assert!(state.db_files.is_open(&name()).await);
            }

            #[tokio::test]
            async fn retry_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = test_state().await;
                let id = corrupt_journal(&state.db_files);

                // WHEN
                let retried = held(&state).await.retry(id).await;

                // THEN
                assert!(retried.is_err());
            }
        }

        mod recover_db {
            use super::*;

            #[tokio::test]
            async fn recover_db_should_resolve_its_records_and_reopen_it() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                own_record(&state.db_files, vec![]);
                state.db_files.close(&name(), DbKind::File, "closed");

                // WHEN
                held(&state).await.recover_db(&name()).await.unwrap();

                // THEN
                assert!(pending_records(&state.db_files).is_empty());
                assert_eq!(nodes(&state).await, 2);
            }

            #[tokio::test]
            async fn recover_db_should_keep_the_records_of_other_dbs() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let record = Record::new(
                    vec![DbName::new("alice", "other")],
                    true,
                    Commit::Record(false),
                );
                let id = state.db_files.begin(&record).unwrap();
                state.db_files.release(id);

                // WHEN
                held(&state).await.recover_db(&name()).await.unwrap();

                // THEN
                assert_eq!(pending_records(&state.db_files).len(), 1);
            }

            #[tokio::test]
            async fn recover_db_with_an_unrecoverable_record_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let undo = unremovable(&state);
                own_record(&state.db_files, undo);
                state.db_files.close(&name(), DbKind::File, "closed");

                // WHEN
                let recovered = held(&state).await.recover_db(&name()).await;

                // THEN
                assert!(recovered.is_err());
                assert_eq!(pending_records(&state.db_files).len(), 1);
                assert!(!state.db_files.is_open(&name()).await);
            }

            #[tokio::test]
            async fn recover_db_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                corrupt_journal(&state.db_files);

                // WHEN
                let recovered = held(&state).await.recover_db(&name()).await;

                // THEN
                assert!(recovered.is_err());
            }
        }

        mod accept_db {
            use super::*;

            #[tokio::test]
            async fn accept_db_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                corrupt_journal(&state.db_files);

                // WHEN
                let accepted = held(&state).await.accept_db(&name()).await;

                // THEN
                assert!(accepted.is_err());
            }

            #[tokio::test]
            async fn accept_db_with_an_interrupted_restore_should_keep_it_pending() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let fs = &state.platform.fs;
                fs.set_io_error(FsOp::Rename, "/data/.staging", ErrorKind::Other);
                let held = held(&state).await;
                assert!(held.restore_db(&name(), DbKind::File).await.is_err());
                fs.clear_faults();

                // WHEN
                let accepted = held.accept_db(&name()).await;

                // THEN
                assert!(
                    accepted
                        .unwrap_err()
                        .description
                        .contains("restore is pending in the file journal")
                );
                assert_eq!(pending_records(&state.db_files).len(), 1);
            }
        }

        mod settled_files_hash {
            use super::*;

            #[tokio::test]
            async fn settled_files_hash_with_an_unreadable_journal_or_failed_io_should_fail() {
                // GIVEN
                let journal = test_state().await;
                corrupt_journal(&journal.db_files);
                let io = with_alice().await;
                io.platform.fs.create_dir_all("/data/alice").unwrap();
                io.platform.fs.write("/data/alice/db", "a").unwrap();
                io.platform.fs.set_io_error(
                    FsOp::Read,
                    "/data/alice/db",
                    std::io::ErrorKind::Other,
                );

                // WHEN
                let hash = async |files: &DbFiles<_>| {
                    files
                        .acquire(write_all(std::slice::from_ref(&name())))
                        .await
                        .settled_files_hash(&name(), DbKind::File)
                        .await
                };
                let unsettled = hash(&journal.db_files).await;
                let unhashed = hash(&io.db_files).await;

                // THEN
                assert!(unsettled.is_err());
                assert!(unhashed.is_err());
            }
        }

        mod add_db {
            use super::*;

            async fn add(state: &ServerState<TestPlatform>) -> ServerResult {
                let add = DbAdd {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::File,
                    files: None,
                };
                run(state, 2, add).await
            }

            #[tokio::test]
            async fn add_db_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = with_alice().await;
                corrupt_journal(&state.db_files);

                // WHEN
                let added = add(&state).await;

                // THEN
                assert!(added.is_err());
                assert!(!state.db_files.is_open(&name()).await);
            }

            #[tokio::test]
            async fn add_db_with_a_stuck_backup_should_leave_it_pending() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data_stage").unwrap();
                let backup = Record::new(vec![], false, Commit::Record(true)).finish(vec![vec![
                    Step::MoveRequired("/data_stage".to_string(), "/data_bak".to_string()),
                ]]);
                state.db_files.journal.begin(&backup).unwrap();
                fs.set_io_error(FsOp::Rename, "/data_stage", ErrorKind::PermissionDenied);

                // WHEN
                let added = add(&state).await;

                // THEN
                assert!(added.is_ok());
                assert!(state.db_files.is_open(&name()).await);
                assert_eq!(pending_records(&state.db_files).len(), 1);
            }

            #[tokio::test]
            async fn add_db_with_a_pending_delete_should_wait_for_cleanup() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                pending_delete(&state).await;

                // WHEN
                let added = add(&state).await;

                // THEN
                assert!(added.is_err());
                assert_eq!(pending_records(&state.db_files).len(), 1);
                assert!(!state.db_files.is_open(&name()).await);
                state.platform.fs.clear_faults();
                add(&state).await.unwrap();
                assert_eq!(nodes(&state).await, 0);
            }

            #[tokio::test]
            async fn add_db_with_a_failed_audit_migration_should_fail_and_remove_its_files() {
                // GIVEN
                let state = with_alice().await;
                legacy_audit(&state);

                // WHEN
                let added = add(&state).await;

                // THEN
                state.platform.fs.clear_faults();
                assert!(added.is_err());
                assert!(!state.platform.fs.exists("/data/alice/db").unwrap());
                assert!(pending_records(&state.db_files).is_empty());
            }

            #[tokio::test]
            async fn add_db_of_a_memory_db_over_a_backup_should_load_the_backup() {
                // GIVEN
                let state = seeded(DbKind::Memory).await;
                run(&state, 4, insert(3)).await.unwrap();
                let remove = crate::action::db_remove::DbRemove {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                };
                run(&state, 5, remove).await.unwrap();
                let add = DbAdd::new(
                    "alice".to_string(),
                    "db".to_string(),
                    DbKind::Memory,
                    &state.db_files,
                )
                .await
                .unwrap();

                // WHEN
                run(&state, 6, add).await.unwrap();

                // THEN
                assert_eq!(nodes(&state).await, 2);
                assert!(!state.platform.fs.exists("/data/alice/db").unwrap());
                assert!(
                    state
                        .platform
                        .fs
                        .exists("/data/alice/backups/db.bak")
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn add_db_of_a_memory_db_over_a_backup_with_failed_io_should_keep_the_backup() {
                // GIVEN
                let state = seeded(DbKind::Memory).await;
                let remove = || crate::action::db_remove::DbRemove {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                };
                run(&state, 4, remove()).await.unwrap();
                let backup = state
                    .platform
                    .fs
                    .read("/data/alice/backups/db.bak")
                    .unwrap();
                let files = state.db_files.files_hash(&name(), DbKind::Memory).unwrap();
                let add = || DbAdd {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::Memory,
                    files,
                };
                let mut index = 4;

                // WHEN
                let failed = crate::db_files::testing::sweep(
                    &state.platform.fs,
                    "/data/alice",
                    async || {
                        index += 2;
                        let added = run(&state, index, add()).await;
                        state.platform.fs.clear_faults();
                        if added.is_ok() {
                            assert_eq!(nodes(&state).await, 2);
                            run(&state, index + 1, remove()).await.unwrap();
                        }
                        added
                    },
                    async || {
                        // THEN
                        let fs = &state.platform.fs;
                        state.db_files.retry_pending().await.unwrap();
                        assert!(!state.db_files.is_open(&name()).await);
                        assert!(!fs.exists("/data/alice/db").unwrap());
                        assert_eq!(fs.read("/data/alice/backups/db.bak").unwrap(), backup);
                    },
                )
                .await;

                // THEN
                assert!(failed > 0);
                assert_eq!(
                    state
                        .platform
                        .fs
                        .read("/data/alice/backups/db.bak")
                        .unwrap(),
                    backup
                );
            }

            #[tokio::test]
            async fn add_db_of_a_memory_db_over_an_unreadable_backup_should_fail() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/backups").unwrap();
                fs.write("/data/alice/backups/db.bak", "not a db").unwrap();
                let add = DbAdd {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::Memory,
                    files: None,
                };

                // WHEN
                let added = run(&state, 2, add).await;

                // THEN
                assert!(added.is_err());
                assert!(!state.db_files.is_open(&name()).await);
                assert!(!fs.exists("/data/alice/db").unwrap());
                assert!(fs.exists("/data/alice/backups/db.bak").unwrap());
            }

            #[tokio::test]
            async fn add_db_over_a_backup_with_a_clock_before_the_epoch_should_fail() {
                // GIVEN
                let state = with_alice().await;
                let fs = &state.platform.fs;
                fs.create_dir_all("/data/alice/backups").unwrap();
                fs.write("/data/alice/backups/db.bak", "").unwrap();
                state
                    .platform
                    .clock
                    .set_now(std::time::UNIX_EPOCH - std::time::Duration::from_secs(1));

                // WHEN
                let added = add(&state).await;

                // THEN
                assert!(added.is_err());
                assert!(!state.db_files.is_open(&name()).await);
                assert!(!fs.exists("/data/alice/db").unwrap());
            }
        }

        mod copy_db {
            use super::*;

            async fn copy(
                state: &ServerState<TestPlatform>,
                from: &DbName,
                to: &DbName,
            ) -> ServerResult {
                state
                    .db_files
                    .acquire(write_all(&[from.clone(), to.clone()]))
                    .await
                    .at(5)
                    .copy_db(from, to, async || Err(ErrorCode::DbError.into()))
                    .await
            }

            async fn copy_to(
                state: &ServerState<TestPlatform>,
                db: &str,
                new_db: &str,
            ) -> ServerResult {
                let copy = DbCopy {
                    owner: "alice".to_string(),
                    db: db.to_string(),
                    new_owner: "alice".to_string(),
                    new_db: new_db.to_string(),
                    db_type: DbKind::File,
                };
                run(state, 5, copy).await
            }

            #[tokio::test]
            async fn copy_db_to_an_invalid_name_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;

                // WHEN
                let copied = copy_to(&state, "db", ".copy").await;

                // THEN
                assert_eq!(
                    copied.unwrap_err().status,
                    StatusCode::from(ErrorCode::DbInvalid)
                );
            }

            #[tokio::test]
            async fn copy_db_of_a_missing_source_should_fail() {
                // GIVEN
                let state = with_alice().await;

                // WHEN
                let copied = copy_to(&state, "db", "copy").await;

                // THEN
                assert_eq!(copied.unwrap_err().status, StatusCode::NOT_FOUND);
                assert!(!state.platform.fs.exists("/data/alice/copy").unwrap());
            }

            #[tokio::test]
            async fn copy_db_onto_a_leftover_audit_should_copy_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state
                    .platform
                    .fs
                    .create_dir_all("/data/alice/audit/copy")
                    .unwrap();

                // WHEN
                copy_to(&state, "db", "copy").await.unwrap();

                // THEN
                assert!(state.db_files.is_open(&DbName::new("alice", "copy")).await);
            }

            #[tokio::test]
            async fn copy_db_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                corrupt_journal(&state.db_files);

                // WHEN
                let copied = copy_to(&state, "db", "copy").await;

                // THEN
                assert!(copied.is_err());
                assert!(!state.platform.fs.exists("/data/alice/copy").unwrap());
            }

            #[tokio::test]
            async fn copy_db_of_a_missing_db_should_fail() {
                // GIVEN
                let state = with_alice().await;

                // WHEN
                let copied = copy(&state, &name(), &DbName::new("alice", "copy")).await;

                // THEN
                assert_eq!(copied.unwrap_err().status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn copy_db_onto_a_leftover_wal_should_keep_it_on_failure() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.platform.fs.write("/data/alice/.copy", "").unwrap();

                // WHEN
                let copied = copy(&state, &name(), &DbName::new("alice", "copy")).await;

                // THEN
                assert!(copied.is_err());
                assert!(!state.platform.fs.exists("/data/alice/copy").unwrap());
                assert!(state.platform.fs.exists("/data/alice/.copy").unwrap());
            }

            #[tokio::test]
            async fn copy_db_to_an_owner_that_is_a_file_should_fail_as_invalid() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.platform.fs.write("/data/bob", "").unwrap();

                // WHEN
                let copied = copy(&state, &name(), &DbName::new("bob", "copy")).await;

                // THEN
                assert_eq!(
                    copied.unwrap_err().status,
                    StatusCode::from(ErrorCode::DbInvalid)
                );
            }
        }

        mod rename_db {
            use super::*;

            async fn rename(state: &ServerState<TestPlatform>) -> ServerResult {
                rename_to(state, "other").await
            }

            async fn rename_to(state: &ServerState<TestPlatform>, new_db: &str) -> ServerResult {
                let rename = DbRename {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    new_owner: "alice".to_string(),
                    new_db: new_db.to_string(),
                };
                run(state, 5, rename).await
            }

            #[tokio::test]
            async fn rename_db_to_an_invalid_name_should_fail_and_keep_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;

                // WHEN
                let renamed = rename_to(&state, ".other").await;

                // THEN
                assert_eq!(
                    renamed.unwrap_err().status,
                    StatusCode::from(ErrorCode::DbInvalid)
                );
                assert_eq!(nodes(&state).await, 2);
            }

            #[tokio::test]
            async fn rename_db_of_a_closed_db_should_fail() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.db_files.close(&name(), DbKind::File, "closed");

                // WHEN
                let renamed = rename(&state).await;

                // THEN
                assert!(renamed.is_err());
                assert!(state.platform.fs.exists("/data/alice/db").unwrap());
            }

            #[tokio::test]
            async fn rename_db_of_a_missing_db_should_fail() {
                // GIVEN
                let state = with_alice().await;

                // WHEN
                let renamed = rename(&state).await;

                // THEN
                assert_eq!(renamed.unwrap_err().status, StatusCode::NOT_FOUND);
            }

            #[tokio::test]
            async fn rename_db_with_a_failed_audit_migration_should_fail_and_keep_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                legacy_audit(&state);

                // WHEN
                let renamed = rename(&state).await;

                // THEN
                state.platform.fs.clear_faults();
                assert!(renamed.is_err());
                assert!(pending_records(&state.db_files).is_empty());
                assert_eq!(nodes(&state).await, 2);
            }

            #[tokio::test]
            async fn rename_db_with_an_unreadable_journal_should_fail_and_keep_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                corrupt_journal(&state.db_files);

                // WHEN
                let renamed = rename(&state).await;

                // THEN
                assert!(renamed.is_err());
                assert_eq!(nodes(&state).await, 2);
            }
        }

        mod delete_db {
            use super::*;

            #[tokio::test]
            async fn delete_db_with_an_unreadable_journal_should_leave_the_removal_pending() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let id = corrupt_journal(&state.db_files);

                // WHEN
                let delete = DbDelete {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                };
                run(&state, 4, delete).await.unwrap();

                // THEN
                assert!(state.platform.fs.exists("/data/alice/db").unwrap());
                repair_journal(&state.db_files, id);
                state.db_files.retry_pending().await.unwrap();
                assert!(pending_records(&state.db_files).is_empty());
            }
        }

        mod delete_user_dbs {
            use super::*;

            #[tokio::test]
            async fn delete_user_dbs_with_an_unreadable_journal_should_leave_the_removal_pending() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let id = corrupt_journal(&state.db_files);

                // WHEN
                let delete = UserDelete {
                    user: "alice".to_string(),
                };
                run(&state, 4, delete).await.unwrap();

                // THEN
                assert!(state.platform.fs.exists("/data/alice").unwrap());
                repair_journal(&state.db_files, id);
                state.db_files.retry_pending().await.unwrap();
                assert!(pending_records(&state.db_files).is_empty());
            }
        }

        mod convert_db {
            use super::*;

            #[tokio::test]
            async fn convert_db_of_an_unopenable_db_should_fail_and_keep_it() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.db_files.close(&name(), DbKind::File, "closed");
                state
                    .platform
                    .fs
                    .set_io_error(FsOp::Open, "/data/alice/db", ErrorKind::Other);
                let convert = DbConvert {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::Memory,
                };

                // WHEN
                let converted = run(&state, 4, convert).await;

                // THEN
                state.platform.fs.clear_faults();
                assert!(converted.is_err());
                held(&state).await.recover_db(&name()).await.unwrap();
                assert_eq!(nodes(&state).await, 2);
            }
        }

        mod backup_db {
            use super::*;

            #[tokio::test]
            async fn backup_db_of_a_missing_db_should_fail() {
                // GIVEN
                let state = with_alice().await;

                // WHEN
                let backup = held(&state).await.backup_db(&name()).await;

                // THEN
                assert_eq!(backup.unwrap_err().status, StatusCode::NOT_FOUND);
            }
        }

        mod restore_db {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn restore_db_with_a_lost_staged_file_should_roll_back_to_the_old_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                run(&state, 4, insert(1)).await.unwrap();
                let held = held(&state).await;
                let wal = held.paths(&name()).wal;
                let gate = state.platform.fs.set_pending(FsOp::SetLen, &wal);
                let restore =
                    tokio::spawn(async move { held.restore_db(&name(), DbKind::File).await });
                crate::utilities::until(async || {
                    pending_records(&state.db_files)
                        .iter()
                        .any(|(_, record)| record.commit == Commit::Record(true))
                })
                .await;
                let records = pending_records(&state.db_files);
                assert_eq!(records.len(), 1);
                let id = records[0].0;

                // WHEN
                remove_any(&state.platform.fs, &state.db_files.staging(id).join("db")).unwrap();
                gate.release();
                let restored = restore.await.unwrap();

                // THEN
                assert!(
                    restored
                        .unwrap_err()
                        .description
                        .contains("missing staged file")
                );
                assert!(pending_records(&state.db_files).is_empty());
                assert_eq!(nodes(&state).await, 3);
            }

            #[tokio::test]
            async fn restore_db_interrupted_and_its_staged_file_lost_should_be_rolled_back_by_the_retry()
             {
                // GIVEN
                let state = seeded(DbKind::File).await;
                run(&state, 4, insert(1)).await.unwrap();
                let fs = &state.platform.fs;
                fs.set_io_error(FsOp::Rename, "/data/.staging", ErrorKind::Other);
                let restored = held(&state).await.restore_db(&name(), DbKind::File).await;
                assert!(restored.is_err());
                let pending = pending_records(&state.db_files);
                assert_eq!(pending[0].1.done, 1);
                remove_any(fs, &state.db_files.staging(pending[0].0).join("db")).unwrap();
                fs.clear_faults();

                // WHEN
                state.db_files.retry_pending().await.unwrap();

                // THEN
                assert!(pending_records(&state.db_files).is_empty());
                assert_eq!(nodes(&state).await, 3);
            }

            #[tokio::test]
            async fn restore_db_interrupted_with_its_staged_file_lost_and_an_unreadable_db_should_stay_pending()
             {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let fs = &state.platform.fs;
                fs.set_io_error(FsOp::Rename, "/data/.staging", ErrorKind::Other);
                let held = held(&state).await;
                assert!(held.restore_db(&name(), DbKind::File).await.is_err());
                let (id, _) = pending_records(&state.db_files)[0];
                remove_any(fs, &state.db_files.staging(id).join("db")).unwrap();
                fs.clear_faults();
                let live = held.paths(&name()).main;
                fs.set_io_error(FsOp::Metadata, &live, ErrorKind::PermissionDenied);

                // WHEN
                let retried = held.retry(id).await;

                // THEN
                assert!(retried.is_err());
                assert_eq!(pending_records(&state.db_files)[0].1.done, 1);
            }

            #[tokio::test]
            async fn restore_db_staging_should_survive_a_crash_before_the_first_move() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let fs = &state.platform.fs;
                fs.sync();
                fs.set_entries_durable(false);
                let held = held(&state).await;
                let paths = held.paths(&name());
                fs.set_io_error(FsOp::Rename, &paths.main, ErrorKind::PermissionDenied);
                let result = held.restore_db(&name(), DbKind::File).await;
                assert!(result.is_err());
                let pending = pending_records(&state.db_files);
                assert_eq!(pending.len(), 1);
                assert_eq!(pending[0].1.commit, Commit::Record(true));
                let staged = held.staging(pending[0].0).join("db");

                // WHEN
                fs.crash();

                // THEN
                assert!(fs.exists(&staged).unwrap());
                assert!(fs.exists(&paths.main).unwrap());
            }

            #[tokio::test]
            async fn restore_db_with_failed_file_operations_should_fail_and_keep_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                run(&state, 4, insert(1)).await.unwrap();
                state.db_files.close(&name(), DbKind::File, "closed");
                legacy_audit(&state);

                for (op, path) in [(FsOp::Rename, LEGACY_AUDIT), (FsOp::Open, "/data/alice/db")] {
                    state.platform.fs.set_io_error(op, path, ErrorKind::Other);

                    // WHEN
                    let restored = held(&state).await.restore_db(&name(), DbKind::File).await;

                    // THEN
                    state.platform.fs.clear_faults();
                    assert!(restored.is_err(), "{op:?}");
                }
                state.db_files.retry_pending().await.unwrap();
                assert_eq!(nodes(&state).await, 3);
            }
        }

        mod rollback_db {
            use super::*;

            #[tokio::test]
            async fn rollback_db_with_failed_file_operations_should_fail_and_keep_the_db() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                run(&state, 4, insert(1)).await.unwrap();
                state.db_files.close(&name(), DbKind::File, "closed");
                legacy_audit(&state);

                for (op, path) in [(FsOp::Rename, LEGACY_AUDIT), (FsOp::Open, "/data/alice/db")] {
                    state.platform.fs.set_io_error(op, path, ErrorKind::Other);

                    // WHEN
                    let rolled_back = held(&state).await.rollback_db(&name(), DbKind::File).await;

                    // THEN
                    state.platform.fs.clear_faults();
                    assert!(rolled_back.is_err(), "{op:?}");
                }
                state.db_files.retry_pending().await.unwrap();
                assert_eq!(nodes(&state).await, 3);
            }
        }

        mod clear_db {
            use super::*;

            #[tokio::test]
            async fn clear_db_of_a_missing_db_should_fail() {
                // GIVEN
                let state = with_alice().await;
                let mut database = Database {
                    db_type: DbKind::File,
                    ..Default::default()
                };

                // WHEN
                let cleared = held(&state)
                    .await
                    .clear_db(&name(), &mut database, DbResource::All)
                    .await;

                // THEN
                assert_eq!(cleared.unwrap_err().status, StatusCode::NOT_FOUND);
            }
        }
    }
}
