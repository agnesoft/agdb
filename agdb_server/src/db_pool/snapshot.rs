//! The files of a database in a snapshot: whether it exists, its kind and stamp, then the
//! database, its backup and the day files of both audits, each tagged with its role. Unpacking lays them out under another
//! data directory, from where `resync_db` installs them.

use crate::archive::Reader;
use crate::archive::Writer;
use crate::config::Config;
use crate::config::default_config;
use crate::db_pool::DbName;
use crate::db_pool::DbPool;
use crate::db_pool::db_audit_dir;
use crate::db_pool::db_backup_audit_dir;
use crate::db_pool::db_backup_file;
use crate::db_pool::db_file;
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
const END: u64 = 0;
const MAIN: u64 = 1;
const BACKUP: u64 = 2;
const AUDIT: u64 = 3;
const BACKUP_AUDIT: u64 = 4;

/// The kind and stamp of an unpacked database.
#[derive(Debug, PartialEq)]
pub(crate) struct Unpacked {
    pub(crate) kind: DbKind,
    pub(crate) stamp: u64,
}

impl<P: ServerPlatform> DbPool<P> {
    /// Writes the files of the database or its absence, `None` if the pool does not hold it. The
    /// database is copied through `temp`.
    pub(crate) async fn snapshot_db<W: Write>(
        &self,
        name: &DbName,
        temp: &Path,
        out: &mut Writer<W>,
    ) -> ServerResult<Option<u64>> {
        let Some(user_db) = self.pool.read().await.get(name).cloned() else {
            out.u64(ABSENT)?;
            return Ok(None);
        };
        let fs = self.fs();
        let stamp = user_db.stamp()?;
        out.u64(PRESENT)?;
        out.u64(kind_tag(user_db.1))?;
        out.u64(stamp)?;

        user_db.0.backup(&temp.to_string_lossy())?;
        let copied = write_file(fs, out, MAIN, "", temp);
        remove_any(fs, temp)?;
        copied?;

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
        Ok(Some(stamp))
    }

    /// Installs the database unpacked under `root` in place of the current one.
    pub(crate) async fn install_db(
        &self,
        name: &DbName,
        kind: DbKind,
        root: &Path,
    ) -> ServerResult {
        self.resync_db(&name.owner, &name.db, kind, root, &self.config)
            .await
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
        let names: Vec<DbName> = self
            .pool
            .write()
            .await
            .drain()
            .map(|(name, _)| name)
            .collect();
        for name in names {
            purge_files(self.fs(), &name, &self.config)?;
        }
        Ok(())
    }

    /// Closes the database, if held, and removes its files.
    pub(crate) async fn purge_db(&self, name: &DbName) -> ServerResult {
        self.pool.write().await.remove(name);
        purge_files(self.fs(), name, &self.config)
    }
}

// WHY: the file paths depend on the data directory only.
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
    purge_files(fs, name, root)?;

    if input.u64()? == ABSENT {
        return Ok(None);
    }

    let kind = kind_of(input.u64()?)?;
    let stamp = input.u64()?;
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
            BACKUP => db_backup_file(owner, db, root),
            AUDIT => db_audit_dir(owner, db, root).join(file_name(&file)?),
            BACKUP_AUDIT => db_backup_audit_dir(owner, db, root).join(file_name(&file)?),
            _ => return Err(storage_error(&format!("unknown snapshot file role {role}"))),
        };

        // WHY: every path is joined under the root.
        fs.create_dir_all(path.parent().unwrap_or(Path::new(&root.data_dir)))?;

        let mut out = fs.open_write_options(
            &path,
            OpenWriteOptions::new().create().truncate().write_only(),
        )?;
        input.stream(&mut out)?;
        out.sync_all()?;
    }

    Ok(Some(Unpacked { kind, stamp }))
}

fn purge_files(fs: &impl Fs, name: &DbName, config: &Config) -> ServerResult {
    let (owner, db) = (name.owner.as_str(), name.db.as_str());

    for path in [
        db_file(owner, db, config),
        db_file(owner, &format!(".{db}"), config),
        db_backup_file(owner, db, config),
        db_audit_dir(owner, db, config),
        db_backup_audit_dir(owner, db, config),
    ] {
        remove_any(fs, &path)?;
    }

    Ok(())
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

// WHY: the name joins a directory of this node, a separator or `..` would escape it.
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
        let mut out = Writer::new(vec![]).unwrap();
        let stamp = state
            .db_pool
            .snapshot_db(&name(), Path::new("/snapshot.tmp"), &mut out)
            .await
            .unwrap();
        (stamp, out.finish().unwrap())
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
                        .install_db(&name(), kind, root)
                        .await
                        .unwrap();

                    // THEN
                    assert_eq!(stamp, Some(3));
                    assert_eq!(unpacked, Some(Unpacked { kind, stamp: 3 }));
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
