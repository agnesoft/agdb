//! The files of a database in a snapshot: whether it exists, its kind and stamp, then the
//! database, its backup and the day files of both audits, each tagged with its role. Unpacking
//! lays them out in the staging directory of a journal record in the layout of the data directory,
//! from where the install switches them in by renames.
//!
//! A database that cannot be opened is written as it is on disk: its file and write-ahead log
//! instead of a copy and no stamp. It is installed the same way and stays unavailable where it does
//! not open either.

use crate::action::Resource;
use crate::archive::Reader;
use crate::archive::Writer;
use crate::config::Config;
use crate::config::default_config;
use crate::db_files::DbName;
use crate::db_files::Held;
use crate::db_files::Paths;
use crate::db_files::Slot;
use crate::db_files::Staged;
use crate::db_files::db_audit_dir;
use crate::db_files::db_backup_audit_dir;
use crate::db_files::db_backup_file;
use crate::db_files::db_file;
use crate::db_files::journal::Commit;
use crate::db_files::journal::Step;
use crate::db_files::slot;
use crate::db_files::text;
use crate::server_db::SERVER_DB_FILE;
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

const TRASH_DIR: &str = ".trash";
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

impl<P: ServerPlatform> Held<P> {
    pub(crate) async fn snapshot_db<W: Write>(
        &self,
        name: &DbName,
        temp: &Path,
        out: &mut Writer<W>,
    ) -> ServerResult<Option<u64>> {
        let slot = match self.slots().get(name) {
            None => None,
            Some(Slot::Unavailable(kind, _)) => Some(Err(*kind)),
            Some(Slot::Open(user_db)) => Some(Ok(user_db.clone())),
        };
        let fs = self.fs();
        let paths = self.paths(name);

        let stamp = match slot {
            None => {
                out.u64(ABSENT)?;
                return Ok(None);
            }
            Some(Err(kind)) => {
                out.u64(UNAVAILABLE)?;
                out.u64(kind_tag(kind))?;
                for (role, path) in [(MAIN, &paths.main), (WAL, &paths.wal)] {
                    if fs.exists(path)? {
                        write_file(fs, out, role, "", path)?;
                    }
                }
                None
            }
            Some(Ok(user_db)) => {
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

        if fs.exists(&paths.backup)? {
            write_file(fs, out, BACKUP, "", &paths.backup)?;
        }

        for (role, dir) in [(AUDIT, &paths.audit), (BACKUP_AUDIT, &paths.backup_audit)] {
            for (file, path) in dir_files(fs, dir)? {
                write_file(fs, out, role, &file, &path)?;
            }
        }

        out.u64(END)?;
        Ok(stamp)
    }

    pub(crate) async fn install_db(
        &self,
        staged: Staged,
        name: &DbName,
        unpacked: Option<Unpacked>,
        stamp: u64,
    ) -> ServerResult {
        let Staged {
            id,
            mut record,
            root,
        } = staged;
        if let Err(e) = self
            .sync_staging(&root)
            .and_then(|()| self.drop_owned(name, false))
        {
            return Err(self.abort(id, &record, e).await);
        }
        let live = self.paths(name);
        let mut phases = vec![moves(&live, &Paths::new(name, &root.join(TRASH_DIR)))];
        if unpacked.is_some() {
            phases.push(moves(&Paths::new(name, &root), &live));
        }
        record.commit = Commit::Record(true);
        record.finish = phases;
        if let Err(e) = self.save(id, &record) {
            return Err(self.abort(id, &record, e).await);
        }

        self.slots().remove(name);
        if let Err(e) = self.finish(id, &mut record).await {
            if let Some(unpacked) = &unpacked {
                self.close(name, unpacked.kind, &e.description);
            }
            return Err(e);
        }

        if let Some(unpacked) = unpacked {
            let opened = self.open_db(name, unpacked.kind);
            self.slots()
                .insert(name.clone(), slot(name, unpacked.kind, opened));
            if self.is_open_sync(name) {
                return self.set_db_stamp(name, stamp).await;
            }
        }

        self.server_db
            .set_tombstone(&Resource::Db(name.clone()), stamp)
            .await
    }

    pub(crate) async fn install_all(
        &self,
        staged: Staged,
        names: &[DbName],
        unpacked: &[(DbName, Option<Unpacked>)],
    ) -> ServerResult {
        let Staged {
            id,
            mut record,
            root,
        } = staged;
        let prepared = self.sync_staging(&root).and_then(|()| {
            names
                .iter()
                .try_for_each(|name| self.drop_owned(name, false))
        });
        if let Err(e) = prepared {
            return Err(self.abort(id, &record, e).await);
        }
        let trash = root.join(TRASH_DIR);
        record.names = names.to_vec();
        record.commit = Commit::Record(true);
        record.finish = vec![
            names
                .iter()
                .flat_map(|name| moves(&self.paths(name), &Paths::new(name, &trash)))
                .collect(),
            unpacked
                .iter()
                .filter(|(_, unpacked)| unpacked.is_some())
                .flat_map(|(name, _)| moves(&Paths::new(name, &root), &self.paths(name)))
                .collect(),
            vec![Step::ReplaceServer(text(&root.join(SERVER_DB_FILE)))],
        ];
        if let Err(e) = self.save(id, &record) {
            return Err(self.abort(id, &record, e).await);
        }

        self.slots().clear();
        let finished = self.finish(id, &mut record).await;
        let reloaded = self.reload().await;
        finished.and(reloaded)
    }
}

fn moves(from: &Paths, to: &Paths) -> Vec<Step> {
    from.current()
        .iter()
        .zip(to.current())
        .map(|(from, to)| Step::Move(text(from), text(to)))
        .chain(
            from.legacy()
                .iter()
                .zip(to.legacy())
                .map(|(from, to)| Step::MoveFile(text(from), text(to))),
        )
        .collect()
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
pub(crate) fn dir_files(fs: &impl Fs, dir: &Path) -> ServerResult<Vec<(String, PathBuf)>> {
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
    use crate::action::db_add::DbAdd;
    use crate::db_files::testing::corrupt_journal;
    use crate::db_files::testing::held;
    use crate::db_files::testing::leave_pending;
    use crate::db_files::testing::name;
    use crate::db_files::testing::nodes;
    use crate::db_files::testing::pending_records;
    use crate::db_files::testing::repair_journal;
    use crate::db_files::testing::run;
    use crate::db_files::testing::seeded;
    use crate::db_files::testing::with_alice;
    use crate::server_error::ServerError;
    use crate::server_state::ServerState;
    use crate::server_state::test_state;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use std::io::ErrorKind;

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

    const TEMP: &str = "/snapshot.tmp";

    async fn snapshot_into(
        state: &ServerState<TestPlatform>,
        limit: usize,
    ) -> ServerResult<(Option<u64>, Vec<u8>)> {
        let mut out = Writer::new(SnapshotOutput::new(limit)).unwrap();
        let stamp = held(state)
            .await
            .snapshot_db(&name(), Path::new(TEMP), &mut out)
            .await?;
        Ok((stamp, out.finish().unwrap().data))
    }

    async fn snapshot(state: &ServerState<TestPlatform>) -> (Option<u64>, Vec<u8>) {
        snapshot_into(state, usize::MAX).await.unwrap()
    }

    async fn install(
        state: &ServerState<TestPlatform>,
        data: &[u8],
        stamp: u64,
    ) -> ServerResult<Option<Unpacked>> {
        let staged = state.db_files.stage(vec![name()]).await.unwrap();
        let mut input = Reader::new(data).unwrap();
        let unpacked = unpack_db(&state.platform.fs, &mut input, &name(), &staged.root).unwrap();
        let reported = unpacked.as_ref().map(|unpacked| Unpacked { ..*unpacked });
        held(state)
            .await
            .install_db(staged, &name(), unpacked, stamp)
            .await?;
        Ok(reported)
    }

    fn wal(state: &ServerState<TestPlatform>) -> PathBuf {
        db_file("alice", ".db", &state.config)
    }

    async fn unavailable(kind: DbKind) -> ServerState<TestPlatform> {
        let state = seeded(kind).await;
        state.db_files.close(&name(), kind, "lost");
        state
    }

    fn staging_is_empty(state: &ServerState<TestPlatform>) -> bool {
        let staging = Path::new(&state.config.data_dir).join(crate::db_files::journal::STAGING_DIR);
        !state.platform.fs.exists(&staging).unwrap()
            || state
                .platform
                .fs
                .read_dir(&staging)
                .unwrap()
                .next()
                .is_none()
    }

    mod held {
        use super::*;

        mod snapshot_db {
            use super::*;

            #[tokio::test]
            async fn snapshot_db_should_install_the_same_db_on_another_node() {
                for kind in [DbKind::Memory, DbKind::Mapped, DbKind::File] {
                    // GIVEN
                    let source = seeded(kind).await;
                    let target = test_state().await;
                    let (stamp, data) = snapshot(&source).await;

                    // WHEN
                    let unpacked = install(&target, &data, 3).await.unwrap();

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
                    assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), Some(3));
                    assert_eq!(nodes(&target).await, 2);
                    assert_eq!(
                        target.db_files.audit("alice", "db").await.unwrap().0.len(),
                        1
                    );
                    assert!(
                        target
                            .platform
                            .fs
                            .exists(db_backup_file("alice", "db", &target.config))
                            .unwrap()
                    );
                    assert!(!source.platform.fs.exists(TEMP).unwrap());
                    assert!(staging_is_empty(&target));
                }
            }

            #[tokio::test]
            async fn snapshot_db_without_a_backup_should_install_without_one() {
                // GIVEN
                let source = with_alice().await;
                let add = DbAdd {
                    owner: "alice".to_string(),
                    db: "db".to_string(),
                    db_type: DbKind::File,
                    files: None,
                };
                run(&source, 2, add).await.unwrap();
                let target = test_state().await;
                let (stamp, data) = snapshot(&source).await;

                // WHEN
                install(&target, &data, 2).await.unwrap();

                // THEN
                assert_eq!(stamp, Some(2));
                assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), Some(2));
                assert!(
                    !target
                        .platform
                        .fs
                        .exists(db_backup_file("alice", "db", &target.config))
                        .unwrap()
                );
            }

            #[tokio::test]
            async fn snapshot_db_with_a_short_output_should_report_the_write_error() {
                for state in [seeded(DbKind::File).await, unavailable(DbKind::File).await] {
                    // GIVEN
                    let (_, complete) = snapshot(&state).await;

                    for capacity in (8..complete.len()).step_by(8) {
                        // WHEN
                        let error = snapshot_into(&state, capacity).await.unwrap_err();

                        // THEN
                        assert!(!error.is_deterministic(), "capacity {capacity}: {error:?}");
                        assert!(!state.platform.fs.exists(TEMP).unwrap());
                    }
                }

                let absent = test_state().await;
                assert!(snapshot_into(&absent, 8).await.is_err());
            }

            #[tokio::test]
            async fn snapshot_db_with_failed_file_operations_should_allow_retry() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let fs = &state.platform.fs;
                let temp = Path::new(TEMP);
                let backup = db_backup_file("alice", "db", &state.config);
                let audit = db_audit_dir("alice", "db", &state.config);
                let audit_file = dir_files(fs, &audit).unwrap().remove(0).1;

                for (operation, path) in [
                    (FsOp::Open, temp),
                    (FsOp::Metadata, temp),
                    (FsOp::Remove, temp),
                    (FsOp::Metadata, &backup),
                    (FsOp::Open, &backup),
                    (FsOp::Metadata, &audit),
                    (FsOp::ReadDir, &audit),
                    (FsOp::ReadDirEntry, &audit_file),
                    (FsOp::Open, &audit_file),
                ] {
                    // WHEN
                    fs.set_io_error(operation, path, ErrorKind::PermissionDenied);
                    let error = snapshot_into(&state, usize::MAX).await.unwrap_err();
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
                assert!(snapshot_into(&state, usize::MAX).await.is_err());
                fs.clear_faults();
                assert!(!fs.exists(temp).unwrap());
            }

            #[tokio::test]
            async fn snapshot_db_with_an_unreadable_stamp_should_leave_the_output_unwritten() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let file = db_file("alice", "db", &state.config);
                let fs = &state.platform.fs;
                fs.set_io_error(FsOp::Write, file, ErrorKind::StorageFull);
                assert!(state.db_files.set_db_stamp(&name(), 5).await.is_err());

                // WHEN
                let mut out = Writer::new(SnapshotOutput::new(usize::MAX)).unwrap();
                let error = held(&state)
                    .await
                    .snapshot_db(&name(), Path::new(TEMP), &mut out)
                    .await
                    .unwrap_err();

                // THEN
                assert!(!error.is_deterministic());
                assert_eq!(out.finish().unwrap().data, b"agdbsnp1");
                assert!(!fs.exists(TEMP).unwrap());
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

                // WHEN
                install(&target, &data, 3).await.unwrap();

                // THEN
                let installed = db_audit_dir("alice", "db", &target.config);
                assert_eq!(dir_files(&target.platform.fs, &installed).unwrap().len(), 1);
                assert!(!target.platform.fs.exists(installed.join("nested")).unwrap());
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unavailable_db_should_install_its_files_on_another_node() {
                for kind in [DbKind::Memory, DbKind::File] {
                    // GIVEN
                    let source = unavailable(kind).await;
                    let target = test_state().await;

                    // WHEN
                    let (stamp, data) = snapshot(&source).await;
                    let unpacked = install(&target, &data, 4).await.unwrap();

                    // THEN
                    assert_eq!(stamp, None);
                    assert_eq!(
                        unpacked,
                        Some(Unpacked {
                            kind,
                            stamp: 0,
                            unavailable: true
                        })
                    );
                    assert_eq!(nodes(&target).await, 2);
                    assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), Some(4));
                    assert_eq!(
                        target.db_files.audit("alice", "db").await.unwrap().0.len(),
                        1
                    );
                }
            }

            #[tokio::test]
            async fn snapshot_db_of_an_unopenable_db_should_install_it_unavailable_on_another_node()
            {
                // GIVEN
                let source = unavailable(DbKind::File).await;
                source.platform.fs.write(wal(&source), b"wal").unwrap();
                let target = test_state().await;
                let (_, data) = snapshot(&source).await;
                let main = db_file("alice", "db", &target.config);
                target
                    .platform
                    .fs
                    .set_io_error(FsOp::Open, &main, ErrorKind::PermissionDenied);

                // WHEN
                install(&target, &data, 4).await.unwrap();

                // THEN
                assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), None);
                assert!(target.db_files.names().await.contains(&name()));
                assert_eq!(
                    target
                        .server_db
                        .tombstone(Resource::Db(name()))
                        .await
                        .unwrap(),
                    4
                );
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
                source.platform.fs.write(wal(&source), b"wal").unwrap();
                let main = db_file("alice", "db", &source.config);

                for (op, path) in [
                    (FsOp::Metadata, main.clone()),
                    (FsOp::Open, main.clone()),
                    (FsOp::Metadata, wal(&source)),
                    (FsOp::Open, wal(&source)),
                ] {
                    source
                        .platform
                        .fs
                        .set_io_error(op, &path, ErrorKind::PermissionDenied);

                    // WHEN
                    let error = snapshot_into(&source, usize::MAX).await.unwrap_err();

                    // THEN
                    assert!(!error.is_deterministic());
                    source.platform.fs.clear_faults();
                }
                let (_, data) = snapshot(&source).await;
                let target = test_state().await;
                assert!(
                    install(&target, &data, 4)
                        .await
                        .unwrap()
                        .unwrap()
                        .unavailable
                );
            }
        }

        mod install_db {
            use super::*;

            #[tokio::test]
            async fn install_db_absent_should_remove_the_db_and_its_files() {
                // GIVEN
                let target = seeded(DbKind::File).await;
                let (_, data) = snapshot(&test_state().await).await;

                // WHEN
                let unpacked = install(&target, &data, 5).await.unwrap();

                // THEN
                assert_eq!(unpacked, None);
                assert!(!target.db_files.names().await.contains(&name()));
                for path in [
                    db_file("alice", "db", &target.config),
                    db_backup_file("alice", "db", &target.config),
                    db_audit_dir("alice", "db", &target.config),
                ] {
                    assert!(!target.platform.fs.exists(&path).unwrap(), "{path:?}");
                }
                assert_eq!(
                    target
                        .server_db
                        .tombstone(Resource::Db(name()))
                        .await
                        .unwrap(),
                    5
                );
                assert!(staging_is_empty(&target));
            }

            #[tokio::test]
            async fn install_db_should_drop_the_pending_records_of_the_db() {
                // GIVEN
                let source = seeded(DbKind::File).await;
                let (_, data) = snapshot(&source).await;
                let target = seeded(DbKind::File).await;
                let pending = target.db_files.stage(vec![name()]).await.unwrap();
                leave_pending(&target.db_files, pending);

                // WHEN
                install(&target, &data, 5).await.unwrap();

                // THEN
                assert!(pending_records(&target.db_files).is_empty());
                assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), Some(5));
            }

            #[tokio::test]
            async fn install_db_with_an_unreadable_journal_should_fail() {
                // GIVEN
                let source = seeded(DbKind::File).await;
                let (_, data) = snapshot(&source).await;
                let target = test_state().await;
                let staged = target.db_files.stage(vec![name()]).await.unwrap();
                let corrupt = corrupt_journal(&target.db_files);

                // WHEN
                let error = held(&target)
                    .await
                    .install_db(staged, &name(), None, 5)
                    .await
                    .unwrap_err();

                // THEN
                assert_eq!(error.description, "storage error: invalid journal record");
                repair_journal(&target.db_files, corrupt);
                drop(data);
            }

            #[tokio::test]
            async fn install_db_failing_to_save_the_record_should_undo_it() {
                // GIVEN
                let source = seeded(DbKind::File).await;
                let (_, data) = snapshot(&source).await;
                let target = seeded(DbKind::File).await;
                let journal =
                    Path::new(&target.config.data_dir).join(crate::db_files::journal::JOURNAL_FILE);
                let staged = target.db_files.stage(vec![name()]).await.unwrap();
                let mut input = Reader::new(&data[..]).unwrap();
                let unpacked =
                    unpack_db(&target.platform.fs, &mut input, &name(), &staged.root).unwrap();
                target.platform.fs.set_io_errors(
                    FsOp::Write,
                    &journal,
                    [Some(ErrorKind::StorageFull), None],
                );

                // WHEN
                let error = held(&target)
                    .await
                    .install_db(staged, &name(), unpacked, 5)
                    .await
                    .unwrap_err();

                // THEN
                assert!(!error.is_deterministic());
                target.platform.fs.clear_faults();
                assert_eq!(nodes(&target).await, 2);
                assert_eq!(target.db_files.db_stamp(&name()).await.unwrap(), Some(3));
                assert!(staging_is_empty(&target));
            }

            #[tokio::test]
            async fn install_db_failing_to_switch_the_files_should_be_finished_by_the_retry() {
                for unpacked in [true, false] {
                    // GIVEN
                    let source = if unpacked {
                        seeded(DbKind::File).await
                    } else {
                        test_state().await
                    };
                    let (_, data) = snapshot(&source).await;
                    let target = seeded(DbKind::File).await;
                    let main = db_file("alice", "db", &target.config);
                    target.platform.fs.set_io_error(
                        FsOp::Rename,
                        &main,
                        ErrorKind::PermissionDenied,
                    );

                    // WHEN
                    let error = install(&target, &data, 5).await.unwrap_err();

                    // THEN
                    assert!(!error.is_deterministic());
                    let queried = target
                        .db_files
                        .exec("alice", "db", agdb_api::Queries(vec![]));
                    let expected = if unpacked {
                        axum::http::StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        axum::http::StatusCode::NOT_FOUND
                    };
                    assert_eq!(queried.await.unwrap_err().status, expected);
                    target.platform.fs.clear_faults();
                    target.db_files.retry_pending().await.unwrap();
                    assert_eq!(target.db_files.is_open(&name()).await, unpacked);
                }
            }

            #[tokio::test]
            async fn install_db_absent_failing_to_switch_a_db_it_does_not_hold_should_fail() {
                // GIVEN
                let target = test_state().await;
                let (_, data) = snapshot(&target).await;
                let main = db_file("alice", "db", &target.config);
                target
                    .platform
                    .fs
                    .set_io_error(FsOp::Metadata, &main, ErrorKind::PermissionDenied);

                // WHEN
                let error: ServerError = install(&target, &data, 5).await.unwrap_err();

                // THEN
                assert!(!error.is_deterministic());
                assert!(target.db_files.names().await.is_empty());
            }
        }

        mod install_all {
            use super::*;

            #[tokio::test]
            async fn install_all_with_an_unreadable_journal_should_fail_and_keep_the_state() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let staged = state.db_files.stage(vec![]).await.unwrap();
                let id = corrupt_journal(&state.db_files);

                // WHEN
                let installed = held(&state).await.install_all(staged, &[name()], &[]).await;

                // THEN
                assert!(installed.is_err());
                repair_journal(&state.db_files, id);
                assert!(pending_records(&state.db_files).is_empty());
                assert_eq!(nodes(&state).await, 2);
            }
        }
    }

    mod unpack_db {
        use super::*;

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

            for (operation, path) in [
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
