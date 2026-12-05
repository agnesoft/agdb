//! The files of a database in a snapshot: whether it exists, its kind and stamp, then the
//! database, its backup and the day files of both audits, each tagged with its role. Unpacking lays them out under another
//! data directory, from where `resync_db` installs them.
//!
//! A database that cannot be opened is written as it is on disk: its file and write-ahead log
//! instead of a copy and no stamp. It is installed the same way and stays unavailable where it does
//! not open either.

use crate::archive::Reader;
use crate::archive::Writer;
use crate::config::Config;
use crate::config::default_config;
use crate::db_pool::DbName;
use crate::db_pool::DbPool;
use crate::db_pool::Slot;
use crate::db_pool::close;
use crate::db_pool::db_audit_dir;
use crate::db_pool::db_backup_audit_dir;
use crate::db_pool::db_backup_file;
use crate::db_pool::db_file;
use crate::db_pool::remove_db_files;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use crate::utilities::remove_any;
use agdb_api::DbKind;
use agdb_api::config_impl::ConfigImpl;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::WriteFile;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

const ABSENT: u64 = 0;
const PRESENT: u64 = 1;
const UNAVAILABLE: u64 = 2;
const END: u64 = 0;
const MAIN: u64 = 1;
const BACKUP: u64 = 2;
const AUDIT: u64 = 3;
const BACKUP_AUDIT: u64 = 4;
const WAL: u64 = 5;

/// The kind and stamp of an unpacked database.
#[derive(Debug, PartialEq)]
pub(crate) struct Unpacked {
    pub(crate) kind: DbKind,
    pub(crate) stamp: u64,
    pub(crate) unavailable: bool,
}

impl<P: ServerPlatform> DbPool<P> {
    pub(crate) async fn snapshot_db<W: Write>(
        &self,
        name: &DbName,
        temp: &Path,
        out: &mut Writer<W>,
    ) -> ServerResult<Option<u64>> {
        let unavailable = self.pool.read().await.get(name).map(|slot| match slot {
            Slot::Broken(kind, _) => Some(*kind),
            _ => None,
        });
        let (owner, db) = (name.owner.as_str(), name.db.as_str());
        let fs = self.fs();

        let stamp = match unavailable {
            None => {
                out.u64(ABSENT)?;
                return Ok(None);
            }
            Some(Some(kind)) => {
                out.u64(UNAVAILABLE)?;
                out.u64(kind_tag(kind))?;
                for (role, path) in [
                    (MAIN, db_file(owner, db, &self.config)),
                    (WAL, db_file(owner, &format!(".{db}"), &self.config)),
                ] {
                    if fs.exists(&path)? {
                        write_file(fs, out, role, "", &path)?;
                    }
                }
                None
            }
            Some(None) => {
                let user_db = self.db(owner, db).await?;
                let stamp = user_db.stamp()?;
                out.u64(PRESENT)?;
                out.u64(kind_tag(user_db.1))?;
                out.u64(stamp)?;

                user_db.0.backup(&temp.to_string_lossy())?;
                let copied = write_file(fs, out, MAIN, "", temp);
                remove_any(fs, temp)?;
                copied?;
                Some(stamp)
            }
        };

        let backup = db_backup_file(&name.owner, &name.db, &self.config);
        if fs.exists(&backup)? {
            write_file(fs, out, BACKUP, "", &backup)?;
        }

        for (role, dir) in [
            (AUDIT, db_audit_dir(&name.owner, &name.db, &self.config)),
            (
                BACKUP_AUDIT,
                db_backup_audit_dir(&name.owner, &name.db, &self.config),
            ),
        ] {
            for (file, path) in dir_files(fs, &dir)? {
                write_file(fs, out, role, &file, &path)?;
            }
        }

        out.u64(END)?;
        Ok(stamp)
    }

    pub(crate) async fn install_db(
        &self,
        name: &DbName,
        unpacked: &Unpacked,
        root: &Path,
    ) -> ServerResult {
        if unpacked.unavailable {
            self.install_unavailable_db(&name.owner, &name.db, unpacked.kind, root)
                .await
        } else {
            self.resync_db(&name.owner, &name.db, unpacked.kind, root, &self.config)
                .await
        }
    }

    /// The names of the held databases, sorted.
    pub(crate) async fn names(&self) -> Vec<DbName> {
        let mut names: Vec<DbName> = self.pool.read().await.keys().cloned().collect();
        names.sort();
        names
    }

    /// Stamps the installed database with the stamp of its snapshot.
    pub(crate) async fn set_db_stamp(&self, name: &DbName, stamp: u64) -> ServerResult {
        self.at(stamp).stamp(&name.owner, &name.db).await
    }

    /// Closes every held database and removes its files.
    pub(crate) async fn purge_all(&self) -> ServerResult {
        let slots: Vec<_> = self.pool.write().await.drain().collect();
        for (name, slot) in slots {
            close(slot).await;
            remove_db_files(self.fs(), &name.owner, &name.db, &self.config)?;
        }
        Ok(())
    }

    /// Closes the database, if held, and removes its files.
    pub(crate) async fn purge_db(&self, name: &DbName) -> ServerResult {
        self.close_db(name).await;
        remove_db_files(self.fs(), &name.owner, &name.db, &self.config)
    }
}

fn root_config(root: &Path) -> Config {
    Arc::new(ConfigImpl {
        data_dir: root.to_string_lossy().to_string(),
        ..default_config()
    })
}

/// Unpacks the files of a database into the data directory of `root`, `None` if it is absent.
pub(crate) fn unpack_db<R: Read>(
    fs: &impl Fs,
    input: &mut Reader<R>,
    name: &DbName,
    root: &Path,
) -> ServerResult<Option<Unpacked>> {
    let root = &root_config(root);
    remove_db_files(fs, &name.owner, &name.db, root)?;

    let tag = input.u64()?;
    if tag == ABSENT {
        return Ok(None);
    }

    let unavailable = tag == UNAVAILABLE;
    let kind = kind_of(input.u64()?)?;
    let stamp = if unavailable { 0 } else { input.u64()? };
    let (owner, db) = (name.owner.as_str(), name.db.as_str());

    loop {
        let role = input.u64()?;
        if role == END {
            break;
        }

        let file = String::from_utf8(input.bytes()?)
            .map_err(|_| storage_error("snapshot file name is not utf-8"))?;
        let path = match role {
            MAIN => db_file(owner, db, root),
            WAL => db_file(owner, &format!(".{db}"), root),
            BACKUP => db_backup_file(owner, db, root),
            AUDIT => db_audit_dir(owner, db, root).join(file_name(&file)?),
            BACKUP_AUDIT => db_backup_audit_dir(owner, db, root).join(file_name(&file)?),
            _ => return Err(storage_error(&format!("unknown snapshot file role {role}"))),
        };

        fs.create_dir_all(path.parent().unwrap_or(Path::new(&root.data_dir)))?;

        let mut out = fs.open_write_options(
            &path,
            OpenWriteOptions::new().create().truncate().write_only(),
        )?;
        input.stream(&mut out)?;
        out.sync_all()?;
    }

    Ok(Some(Unpacked {
        kind,
        stamp,
        unavailable,
    }))
}

fn write_file<W: Write>(
    fs: &impl Fs,
    out: &mut Writer<W>,
    role: u64,
    file: &str,
    path: &Path,
) -> ServerResult {
    let mut input = fs.open_read(path)?;
    let len = fs.metadata(path)?.len;
    out.u64(role)?;
    out.bytes(file.as_bytes())?;
    out.stream(&mut input, len)
}

/// The regular files directly in `dir`, sorted by name, none if it does not exist.
fn dir_files(fs: &impl Fs, dir: &Path) -> ServerResult<Vec<(String, PathBuf)>> {
    if !fs.exists(dir)? {
        return Ok(vec![]);
    }

    let mut files = vec![];
    for entry in fs.read_dir(dir)? {
        let entry = entry?;
        if entry.file_type().is_file() {
            files.push((
                entry.file_name().to_string_lossy().to_string(),
                entry.path().to_path_buf(),
            ));
        }
    }

    files.sort();
    Ok(files)
}

fn file_name(file: &str) -> ServerResult<&str> {
    if file.is_empty() || file == "." || file == ".." || file.contains(['/', '\\']) {
        return Err(storage_error(&format!(
            "invalid snapshot file name '{file}'"
        )));
    }

    Ok(file)
}

fn kind_tag(kind: DbKind) -> u64 {
    match kind {
        DbKind::Memory => 0,
        DbKind::Mapped => 1,
        DbKind::File => 2,
    }
}

fn kind_of(tag: u64) -> ServerResult<DbKind> {
    match tag {
        0 => Ok(DbKind::Memory),
        1 => Ok(DbKind::Mapped),
        2 => Ok(DbKind::File),
        _ => Err(storage_error(&format!("unknown snapshot db kind {tag}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use agdb::QueryBuilder;
    use agdb_api::Queries;
    use agplatform::test_platform::TestPlatform;

    struct SnapshotOutput {
        data: Vec<u8>,
        limit: usize,
    }

    impl SnapshotOutput {
        fn new(limit: usize) -> Self {
            Self {
                data: Vec::new(),
                limit,
            }
        }
    }

    impl Write for SnapshotOutput {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let size = data.len().min(self.limit - self.data.len());
            self.data.extend_from_slice(&data[..size]);
            Ok(size)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn name() -> DbName {
        DbName::new("alice", "db")
    }

    async fn seeded(kind: DbKind) -> ServerState<TestPlatform> {
        let state = test_state().await;
        let pool = state.db_pool.at(3);
        pool.add_db("alice", "db", kind).await.unwrap();
        pool.exec_mut(
            "alice",
            "db",
            "alice",
            Queries(vec![QueryBuilder::insert().nodes().count(2).query().into()]),
        )
        .await
        .unwrap();
        pool.backup_db("alice", "db").await.unwrap();
        state
    }

    async fn snapshot(state: &ServerState<TestPlatform>) -> (Option<u64>, Vec<u8>) {
        let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();
        let stamp = state
            .db_pool
            .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
            .await
            .unwrap();
        (stamp, out.finish().unwrap().data)
    }

    async fn nodes(state: &ServerState<TestPlatform>) -> u64 {
        state
            .db_pool
            .exec(
                "alice",
                "db",
                Queries(vec![QueryBuilder::select().node_count().query().into()]),
            )
            .await
            .unwrap()[0]
            .result
    }

    mod db_pool {
        use super::*;

        mod snapshot_db {
            use super::*;
            use agplatform::test_platform::test_fs::FsOp;
            use std::io::ErrorKind;

            #[tokio::test]
            async fn snapshot_db_with_a_short_output_should_report_the_write_error() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let (_, complete) = snapshot(&state).await;
                let temp = Path::new("/snapshot.tmp");

                for capacity in [8, 16, 24, 32, 40, complete.len() - 8] {
                    // WHEN
                    let mut out = Writer::new(SnapshotOutput::new(capacity)).unwrap();
                    let error = state
                        .db_pool
                        .snapshot_db(&name(), temp, &mut out)
                        .await
                        .unwrap_err();

                    // THEN
                    assert!(!error.is_deterministic(), "capacity {capacity}: {error:?}");
                    assert!(!state.platform.fs.exists(temp).unwrap());
                    assert_eq!(nodes(&state).await, 2);
                }

                let mut out = Writer::new(SnapshotOutput::new(8)).unwrap();
                assert!(
                    state
                        .db_pool
                        .snapshot_db(&DbName::new("alice", "absent"), temp, &mut out)
                        .await
                        .is_err()
                );
            }

            #[tokio::test]
            async fn snapshot_db_with_failed_file_operations_should_allow_retry() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let fs = &state.platform.fs;
                let temp = Path::new("/snapshot.tmp");
                let backup = db_backup_file("alice", "db", &state.config);
                let audit = db_audit_dir("alice", "db", &state.config);
                let audit_file = dir_files(fs, &audit).unwrap().remove(0).1;

                for (operation, path) in [
                    (FsOp::Metadata, temp),
                    (FsOp::Remove, temp),
                    (FsOp::Metadata, &backup),
                    (FsOp::Open, &backup),
                    (FsOp::Metadata, &audit),
                    (FsOp::ReadDir, &audit),
                    (FsOp::ReadDirEntry, &audit_file),
                    (FsOp::Open, &audit_file),
                    (FsOp::Metadata, &audit_file),
                ] {
                    // WHEN
                    fs.set_io_error(operation, path, ErrorKind::PermissionDenied);
                    let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();
                    let error = state
                        .db_pool
                        .snapshot_db(&name(), temp, &mut out)
                        .await
                        .unwrap_err();
                    fs.clear_faults();

                    // THEN
                    assert!(
                        !error.is_deterministic(),
                        "{operation:?} {path:?}: {error:?}"
                    );
                    assert_eq!(snapshot(&state).await.0, Some(3));
                }

                fs.set_io_errors(
                    FsOp::Metadata,
                    temp,
                    [None, Some(ErrorKind::PermissionDenied), None],
                );
                let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();
                let error = state
                    .db_pool
                    .snapshot_db(&name(), temp, &mut out)
                    .await
                    .unwrap_err();
                fs.clear_faults();
                assert!(!error.is_deterministic());
                assert!(!fs.exists(temp).unwrap());

                fs.remove_file(&backup).unwrap();
                assert_eq!(snapshot(&state).await.0, Some(3));
            }

            #[tokio::test]
            async fn snapshot_db_with_an_unreadable_stamp_should_leave_the_output_unwritten() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let file = db_file("alice", "db", &state.config);
                let fs = &state.platform.fs;
                fs.set_io_error(FsOp::Write, file, ErrorKind::StorageFull);
                assert!(state.db_pool.set_db_stamp(&name(), 5).await.is_err());
                let temp = Path::new("/snapshot.tmp");
                let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();

                // WHEN
                let error = state
                    .db_pool
                    .snapshot_db(&name(), temp, &mut out)
                    .await
                    .unwrap_err();

                // THEN
                assert!(!error.is_deterministic());
                assert_eq!(out.finish().unwrap().data, b"agdbsnp1");
                assert!(!fs.exists(temp).unwrap());
            }

            #[tokio::test]
            async fn snapshot_db_should_install_the_same_db_on_another_node() {
                for kind in [DbKind::Memory, DbKind::Mapped, DbKind::File] {
                    // GIVEN
                    let source = seeded(kind).await;
                    let target = test_state().await;
                    let (stamp, data) = snapshot(&source).await;
                    let root = Path::new("/unpacked");

                    // WHEN
                    let mut input = Reader::new(&data[..]).unwrap();
                    let unpacked =
                        unpack_db(&target.platform.fs, &mut input, &name(), root).unwrap();
                    target
                        .db_pool
                        .install_db(&name(), unpacked.as_ref().unwrap(), root)
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(stamp, Some(3));
                    assert_eq!(
                        unpacked,
                        Some(Unpacked {
                            kind,
                            stamp: 3,
                            unavailable: false
                        })
                    );
                    assert_eq!(target.db_pool.db_stamp(&name()).await.unwrap(), Some(3));
                    assert_eq!(nodes(&target).await, 2);
                    assert_eq!(
                        target.db_pool.audit("alice", "db").await.unwrap().0.len(),
                        1
                    );
                    assert!(
                        target
                            .platform
                            .fs
                            .exists(db_backup_file("alice", "db", &target.config))
                            .unwrap()
                    );
                    assert!(!source.platform.fs.exists("/snapshot.tmp").unwrap());
                }
            }

            #[tokio::test]
            async fn snapshot_db_should_skip_the_directories_in_the_audit() {
                // GIVEN
                let source = seeded(DbKind::Memory).await;
                let audit = db_audit_dir("alice", "db", &source.config);
                source
                    .platform
                    .fs
                    .create_dir_all(audit.join("nested"))
                    .unwrap();
                let (_, data) = snapshot(&source).await;
                let target = test_state().await;
                let root = Path::new("/unpacked");

                // WHEN
                let mut input = Reader::new(&data[..]).unwrap();
                unpack_db(&target.platform.fs, &mut input, &name(), root).unwrap();

                // THEN
                let unpacked = db_audit_dir("alice", "db", &root_config(root));
                assert_eq!(dir_files(&target.platform.fs, &unpacked).unwrap().len(), 1);
                assert!(!target.platform.fs.exists(unpacked.join("nested")).unwrap());
            }

            #[tokio::test]
            async fn snapshot_db_of_a_missing_db_should_unpack_as_none() {
                // GIVEN
                let state = test_state().await;
                let stale = db_file("alice", "db", &root_config(Path::new("/unpacked")));
                state.platform.fs.create_dir_all("/unpacked/alice").unwrap();
                state.platform.fs.write(&stale, b"stale").unwrap();

                // WHEN
                let (stamp, data) = snapshot(&state).await;
                let mut input = Reader::new(&data[..]).unwrap();
                let unpacked = unpack_db(
                    &state.platform.fs,
                    &mut input,
                    &name(),
                    Path::new("/unpacked"),
                );

                // THEN
                assert_eq!(stamp, None);
                assert_eq!(unpacked.unwrap(), None);
                assert!(!state.platform.fs.exists(&stale).unwrap());
            }

            async fn unavailable(kind: DbKind) -> ServerState<TestPlatform> {
                let state = seeded(kind).await;
                state.db_pool.pool.write().await.insert(
                    name(),
                    crate::db_pool::Slot::Broken(kind, "lost".to_string()),
                );
                state
            }

            fn wal(state: &ServerState<TestPlatform>) -> PathBuf {
                db_file("alice", ".db", &state.config)
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unavailable_db_should_install_its_files_on_another_node() {
                for kind in [DbKind::Memory, DbKind::File] {
                    // GIVEN
                    let source = unavailable(kind).await;
                    let target = test_state().await;
                    let root = Path::new("/unpacked");

                    // WHEN
                    let (stamp, data) = snapshot(&source).await;
                    let mut input = Reader::new(&data[..]).unwrap();
                    let unpacked = unpack_db(&target.platform.fs, &mut input, &name(), root)
                        .unwrap()
                        .unwrap();
                    target
                        .db_pool
                        .install_db(&name(), &unpacked, root)
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(stamp, None);
                    assert_eq!(
                        unpacked,
                        Unpacked {
                            kind,
                            stamp: 0,
                            unavailable: true
                        }
                    );
                    assert_eq!(nodes(&target).await, 2);
                    assert_eq!(
                        target.db_pool.audit("alice", "db").await.unwrap().0.len(),
                        1
                    );
                }
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unavailable_db_with_a_short_output_should_report_the_write_error()
             {
                // GIVEN
                let state = unavailable(DbKind::File).await;
                let (_, complete) = snapshot(&state).await;

                for capacity in [8, 16, 24, complete.len() - 8] {
                    // WHEN
                    let mut out = Writer::new(SnapshotOutput::new(capacity)).unwrap();
                    let error = state
                        .db_pool
                        .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
                        .await
                        .unwrap_err();

                    // THEN
                    assert!(!error.is_deterministic(), "capacity {capacity}: {error:?}");
                }
            }

            #[tokio::test]
            async fn snapshot_db_of_a_busy_db_should_fail_as_busy() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state
                    .db_pool
                    .pool
                    .write()
                    .await
                    .insert(name(), crate::db_pool::Slot::Busy(DbKind::File));
                let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();

                // WHEN
                let error = state
                    .db_pool
                    .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.description, "db busy: alice/db");
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unopenable_db_should_install_it_unavailable_on_another_node()
            {
                // GIVEN
                let source = unavailable(DbKind::File).await;
                source.platform.fs.write(wal(&source), b"wal").unwrap();
                let target = test_state().await;
                let root = Path::new("/unpacked");
                let (_, data) = snapshot(&source).await;
                let mut input = Reader::new(&data[..]).unwrap();
                let unpacked = unpack_db(&target.platform.fs, &mut input, &name(), root)
                    .unwrap()
                    .unwrap();
                let main = db_file("alice", "db", &target.config);
                target.platform.fs.set_io_error(
                    FsOp::Open,
                    &main,
                    std::io::ErrorKind::PermissionDenied,
                );

                // WHEN
                target
                    .db_pool
                    .install_db(&name(), &unpacked, root)
                    .await
                    .unwrap();

                // THEN
                let error = target.db_pool.db_stamp(&name()).await.unwrap();
                assert_eq!(error, None);
                assert!(target.db_pool.names().await.contains(&name()));
                target.platform.fs.clear_faults();
                assert_eq!(
                    target.platform.fs.read(&main).unwrap(),
                    source
                        .platform
                        .fs
                        .read(db_file("alice", "db", &source.config))
                        .unwrap()
                );
                assert_eq!(target.platform.fs.read(wal(&target)).unwrap(), b"wal");
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unavailable_db_with_failed_file_operations_should_allow_retry()
             {
                // GIVEN
                let source = unavailable(DbKind::File).await;
                let main = db_file("alice", "db", &source.config);
                for op in [FsOp::Open, FsOp::Metadata] {
                    source.platform.fs.set_io_error(
                        op,
                        &main,
                        std::io::ErrorKind::PermissionDenied,
                    );
                    let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();

                    // WHEN
                    let error = source
                        .db_pool
                        .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
                        .await
                        .unwrap_err();

                    // THEN
                    assert!(!error.is_deterministic());
                    source.platform.fs.clear_faults();
                }
                let (_, data) = snapshot(&source).await;
                let mut input = Reader::new(&data[..]).unwrap();
                let unpacked = unpack_db(
                    &source.platform.fs,
                    &mut input,
                    &name(),
                    Path::new("/unpacked"),
                )
                .unwrap();
                assert!(unpacked.unwrap().unavailable);
            }

            #[tokio::test]
            async fn snapshot_db_failing_copy_should_fail_and_remove_the_copy() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                state.platform.fs.set_io_error(
                    agplatform::test_platform::test_fs::FsOp::Open,
                    "/snapshot.tmp",
                    std::io::ErrorKind::PermissionDenied,
                );

                // WHEN
                let mut out = Writer::new(vec![]).unwrap();
                let result = state
                    .db_pool
                    .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
                    .await;

                // THEN
                assert!(result.is_err());
                assert!(!state.platform.fs.exists("/snapshot.tmp").unwrap());
            }
        }

        mod purge_db {
            use super::*;

            #[tokio::test]
            async fn purge_db_should_close_the_db_and_remove_its_files() {
                // GIVEN
                let state = seeded(DbKind::File).await;

                // WHEN
                state.db_pool.purge_db(&name()).await.unwrap();
                state.db_pool.purge_db(&name()).await.unwrap();

                // THEN
                let fs = &state.platform.fs;
                assert_eq!(state.db_pool.db_stamp(&name()).await.unwrap(), None);
                assert!(!fs.exists(db_file("alice", "db", &state.config)).unwrap());
                assert!(
                    !fs.exists(db_backup_file("alice", "db", &state.config))
                        .unwrap()
                );
                assert!(
                    !fs.exists(db_audit_dir("alice", "db", &state.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn purge_db_should_remove_the_leftovers_of_failed_writes() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let config = &state.config;
                let swap = crate::db_pool::db_swap_file("alice", "db", config);
                let restore_swap = crate::db_pool::db_restore_swap_file("alice", "db", config);
                let audit_swap = crate::db_pool::db_audit_swap_dir("alice", "db", config);
                let leftovers = [
                    crate::utilities::swap_marker(&swap),
                    swap,
                    crate::utilities::swap_marker(&restore_swap),
                    restore_swap,
                    crate::utilities::swap_marker(&audit_swap),
                    audit_swap.join("1"),
                    crate::db_pool::db_restore_file("alice", "db", config),
                    crate::db_pool::db_backup_temp_file("alice", "db", config),
                    crate::db_pool::db_resync_temp_file("alice", "db", config),
                    crate::db_pool::db_audit_legacy_file("alice", "db", config),
                    crate::db_pool::db_backup_audit_legacy_file("alice", "db", config),
                ];
                let fs = &state.platform.fs;
                for path in &leftovers {
                    fs.create_dir_all(path.parent().unwrap()).unwrap();
                    fs.write(path, "x").unwrap();
                }

                // WHEN
                state.db_pool.purge_db(&name()).await.unwrap();

                // THEN
                for path in &leftovers {
                    assert!(!fs.exists(path).unwrap(), "{}", path.display());
                }
            }
        }

        mod purge_all {
            use super::*;

            #[tokio::test]
            async fn purge_all_with_a_failed_remove_should_report_the_storage_error() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let file = db_file("alice", "db", &state.config);
                state.platform.fs.set_io_error(
                    agplatform::test_platform::test_fs::FsOp::Remove,
                    &file,
                    std::io::ErrorKind::PermissionDenied,
                );

                // WHEN
                let error = state.db_pool.purge_all().await.unwrap_err();

                // THEN
                assert!(error.description.contains("simulated Remove failure"));
                assert!(state.platform.fs.exists(&file).unwrap());
            }
        }
    }

    mod unpack_db {
        use super::*;
        use agplatform::test_platform::test_fs::FsOp;
        use std::io::ErrorKind;

        fn record(kind: u64, files: &[(u64, &str)]) -> Vec<u8> {
            let mut out = Writer::new(vec![]).unwrap();
            out.u64(PRESENT).unwrap();
            out.u64(kind).unwrap();
            out.u64(1).unwrap();
            for (role, file) in files {
                out.u64(*role).unwrap();
                out.bytes(file.as_bytes()).unwrap();
                out.stream(&mut &b"x"[..], 1).unwrap();
            }
            out.u64(END).unwrap();
            out.finish().unwrap()
        }

        #[tokio::test]
        async fn unpack_db_with_truncated_fields_should_report_the_read_error() {
            let state = test_state().await;
            let data = record(0, &[(MAIN, "")]);
            for end in 8..data.len() {
                let mut input = Reader::new(&data[..end]).unwrap();
                let error = unpack_db(
                    &state.platform.fs,
                    &mut input,
                    &name(),
                    Path::new("/unpacked"),
                )
                .unwrap_err();
                assert!(
                    error.description.contains("snapshot truncated"),
                    "prefix {end}: {error:?}"
                );
            }
        }

        #[tokio::test]
        async fn unpack_db_with_failed_file_operations_should_allow_retry() {
            // GIVEN
            let state = test_state().await;
            let fs = &state.platform.fs;
            let root = Path::new("/unpacked");
            let data = record(0, &[(MAIN, "")]);
            let file = db_file("alice", "db", &root_config(root));
            fs.create_dir_all(file.parent().unwrap()).unwrap();
            fs.write(&file, b"old").unwrap();

            for (operation, path) in [
                (FsOp::Remove, file.as_path()),
                (FsOp::CreateDir, file.parent().unwrap()),
                (FsOp::Open, file.as_path()),
                (FsOp::Write, file.as_path()),
                (FsOp::SyncAll, file.as_path()),
            ] {
                // WHEN
                fs.set_io_error(operation, path, ErrorKind::PermissionDenied);
                let error =
                    unpack_db(fs, &mut Reader::new(&data[..]).unwrap(), &name(), root).unwrap_err();
                fs.clear_faults();

                // THEN
                assert!(
                    !error.is_deterministic(),
                    "{operation:?} {path:?}: {error:?}"
                );
                let unpacked = unpack_db(fs, &mut Reader::new(&data[..]).unwrap(), &name(), root)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    unpacked,
                    Unpacked {
                        kind: DbKind::Memory,
                        stamp: 1,
                        unavailable: false
                    }
                );
                assert_eq!(fs.read(&file).unwrap(), b"x");
            }
        }

        #[tokio::test]
        async fn unpack_db_invalid_record_should_fail() {
            // GIVEN
            let state = test_state().await;
            let root = Path::new("/unpacked");
            let invalid = [
                (record(9, &[]), "unknown snapshot db kind 9"),
                (record(0, &[(7, "")]), "unknown snapshot file role 7"),
                (
                    record(0, &[(AUDIT, "../x")]),
                    "invalid snapshot file name '../x'",
                ),
                (record(0, &[(AUDIT, "")]), "invalid snapshot file name ''"),
                (
                    record(0, &[(BACKUP_AUDIT, "..")]),
                    "invalid snapshot file name '..'",
                ),
                (record(0, &[(AUDIT, ".")]), "invalid snapshot file name '.'"),
            ];

            for (data, error) in invalid {
                // WHEN
                let mut input = Reader::new(&data[..]).unwrap();
                let result = unpack_db(&state.platform.fs, &mut input, &name(), root);

                // THEN
                assert_eq!(
                    result.unwrap_err().description,
                    format!("storage error: {error}")
                );
            }
        }

        #[tokio::test]
        async fn unpack_db_non_utf8_file_name_should_fail() {
            // GIVEN
            let state = test_state().await;
            let root = Path::new("/unpacked");
            let mut out = Writer::new(vec![]).unwrap();
            out.u64(PRESENT).unwrap();
            out.u64(0).unwrap();
            out.u64(1).unwrap();
            out.u64(AUDIT).unwrap();
            out.bytes(&[0xff]).unwrap();
            let data = out.finish().unwrap();

            // WHEN
            let mut input = Reader::new(&data[..]).unwrap();
            let result = unpack_db(&state.platform.fs, &mut input, &name(), root);

            // THEN
            assert_eq!(
                result.unwrap_err().description,
                "storage error: snapshot file name is not utf-8"
            );
        }
    }
}
