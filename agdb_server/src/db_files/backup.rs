//! The backup of the whole node for disaster recovery: every user database, the server db and the
//! cluster log, copied into `<data_dir>_stage` in the layout of the data directory and switched to
//! `<data_dir>_bak` by renames under the journal. A user database is copied under the read locks of
//! all its parts, an open one through agdb, an unavailable one as its files. The log is copied
//! last. The caller holds the log and takes the exclusive changes lock while copying, so a node
//! started from the backup can replay the log over the captured catalog and files.

use crate::db_files::DbFiles;
use crate::db_files::DbName;
use crate::db_files::Paths;
use crate::db_files::Slot;
use crate::db_files::journal::Commit;
use crate::db_files::journal::Record;
use crate::db_files::journal::Step;
use crate::db_files::locks::ALL;
use crate::db_files::locks::LockSet;
use crate::db_files::snapshot::dir_files;
use crate::db_files::text;
use crate::server_db::SERVER_DB_FILE;
use crate::server_db::ServerStorage;
use crate::server_error::ServerResult;
use crate::server_state::ServerPlatform;
use crate::utilities::get_size;
use crate::utilities::now_secs;
use crate::utilities::remove_any;
use crate::utilities::sync_parents;
use agdb::DbImpl;
use agdb_api::AdminBackup;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::WriteFile;
use std::path::Path;
use std::path::PathBuf;

impl<P: ServerPlatform> DbFiles<P> {
    pub(crate) async fn backup_node(
        &self,
        log: &DbImpl<ServerStorage<P>>,
        log_file: &str,
    ) -> ServerResult<AdminBackup> {
        self.settle_node().await?;
        let stage = sibling(self.data_dir(), "stage");
        let bak = sibling(self.data_dir(), "bak");
        let old = sibling(self.data_dir(), "old");
        let fs = self.fs();
        remove_any(fs, &stage)?;
        fs.create_dir_all(&stage)?;
        let mut unavailable = vec![];
        let changes = self.changes.write().await;

        for name in self.names().await {
            let _held = self.acquire(LockSet::new().read(&name, &ALL)).await;
            if !self.backup_db_files(&name, &stage)? {
                unavailable.push(format!("{}/{}", name.owner, name.db));
            }
        }

        let server = stage.join(SERVER_DB_FILE);
        self.server_db.db.backup(&text(&server))?;
        synced(fs, &server)?;
        let log_copy = stage.join(log_file);
        log.backup(&text(&log_copy))?;
        synced(fs, &log_copy)?;
        drop(changes);

        sync_dirs(fs, &stage).and_then(|()| sync_parents(fs, &[&stage]))?;

        let mut record = Record::new(vec![], false, Commit::Record(true))
            .undo(vec![Step::Move(text(&old), text(&bak))])
            .finish(vec![
                vec![Step::Move(text(&bak), text(&old))],
                vec![Step::MoveRequired(text(&stage), text(&bak))],
                vec![Step::Remove(text(&old))],
            ]);
        let id = self.begin(&record)?;
        self.finish(id, &mut record).await?;

        Ok(AdminBackup {
            size: get_size(fs, &bak)?,
            time: now_secs(self.platform.clock()),
            unavailable,
        })
    }

    async fn settle_node(&self) -> ServerResult {
        for (id, mut record) in self.journal.pending()? {
            if !record.owned
                && record.names.is_empty()
                && record.commit == Commit::Record(true)
                && !self.actives().contains(&id)
            {
                self.settled(id, &mut record).await?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_staging(&self, root: &Path) -> ServerResult {
        let fs = self.fs();
        sync_dirs(fs, root)?;
        sync_parents(fs, &[root, &self.data_dir().join(super::STAGING_DIR)])
    }

    fn backup_db_files(&self, name: &DbName, stage: &Path) -> ServerResult<bool> {
        let fs = self.fs();
        let live = self.paths(name);
        let target = Paths::new(name, stage);
        let open = match self.slots().get(name) {
            Some(Slot::Open(user_db)) => Some(user_db.clone()),
            Some(Slot::Unavailable(..)) => None,
            None => return Ok(true),
        };

        let available = match open {
            Some(user_db) => {
                fs.create_dir_all(parent(&target.main))?;
                user_db.0.backup(&text(&target.main))?;
                synced(fs, &target.main)?;
                true
            }
            None => {
                copy_file(fs, &live.main, &target.main)?;
                copy_file(fs, &live.wal, &target.wal)?;
                false
            }
        };

        for (from, to) in [
            (&live.backup, &target.backup),
            (&live.audit_legacy, &target.audit_legacy),
            (&live.backup_audit_legacy, &target.backup_audit_legacy),
        ] {
            copy_file(fs, from, to)?;
        }
        for (from, to) in [
            (&live.audit, &target.audit),
            (&live.backup_audit, &target.backup_audit),
        ] {
            for (file, path) in dir_files(fs, from)? {
                copy_file(fs, &path, &to.join(file))?;
            }
        }

        Ok(available)
    }
}

fn sibling(data_dir: &Path, suffix: &str) -> PathBuf {
    let mut name = data_dir.as_os_str().to_owned();
    name.push(format!("_{suffix}"));
    PathBuf::from(name)
}

fn sync_dirs(fs: &impl Fs, dir: &Path) -> ServerResult {
    for entry in fs.read_dir(dir)? {
        let entry = entry?;
        if entry.file_type().is_dir() {
            sync_dirs(fs, entry.path())?;
        }
    }
    fs.sync_dir(dir)?;
    Ok(())
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

fn copy_file(fs: &impl Fs, from: &Path, to: &Path) -> ServerResult {
    if fs.metadata(from).is_ok_and(|m| m.file_type.is_file()) {
        fs.create_dir_all(parent(to))?;
        fs.copy(from, to)?;
        synced(fs, to)?;
    }
    Ok(())
}

fn synced(fs: &impl Fs, path: &Path) -> ServerResult {
    fs.open_write_options(path, OpenWriteOptions::new().write_only())?
        .sync_all()?;
    sync_parents(fs, &[path])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_files::testing::seeded;
    use agdb_api::DbKind;

    mod db_files {
        use super::*;

        mod backup_db_files {
            use super::*;

            #[tokio::test]
            async fn backup_db_files_of_a_removed_db_should_copy_nothing() {
                // GIVEN
                let state = seeded(DbKind::File).await;
                let stage = Path::new("/stage");

                // WHEN
                let available = state
                    .db_files
                    .backup_db_files(&DbName::new("alice", "removed"), stage)
                    .unwrap();

                // THEN
                assert!(available);
                assert!(!state.platform.fs.exists(stage).unwrap());
            }
        }
    }
}
