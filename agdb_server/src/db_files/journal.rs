//! The local journal of the file operations. A record is written before an operation touches any
//! file and dropped once it is done, so after a crash or a failure the record tells what to undo or
//! to finish. A committed record whose staged entry is gone before it is moved in is rolled back by
//! its undo instead. Each record has its own staging directory under the data directory for the
//! files it prepares. The journal is an agdb database synced on every commit, never replicated.

use crate::db_files::DbName;
use crate::server_db::ServerStorage;
use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use crate::server_state::ServerPlatform;
use agdb::AgdbSerialize;
use agdb::DbImpl;
use agdb::DbSerialize;
use agdb::QueryBuilder;
use agdb::StorageConfig;
use agdb::SyncMode;
use agdb_api::DbKind;
use std::sync::Arc;

pub(crate) const JOURNAL_FILE: &str = "agdb_server.journal";
pub(crate) const STAGING_DIR: &str = ".staging";
const RECORD: &str = "record";

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub(crate) enum Commit {
    Record(bool),
    Added(DbName),
    Deleted(DbName),
    UserDeleted(String),
    Converted(DbName, DbKind),
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub(crate) enum Step {
    Move(String, String),
    MoveFile(String, String),
    Remove(String),
    RemoveFile(String),
    SyncAudit(String, String),
    TrimAudit(String, u64),
    Stamp(DbName, DbKind, u64),
    ReplaceServer(String),
    MoveRequired(String, String),
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub(crate) struct Record {
    pub(crate) names: Vec<DbName>,
    pub(crate) owned: bool,
    pub(crate) commit: Commit,
    pub(crate) undo: Vec<Step>,
    pub(crate) finish: Vec<Vec<Step>>,
    pub(crate) done: u64,
}

impl Record {
    pub(crate) fn new(names: Vec<DbName>, owned: bool, commit: Commit) -> Self {
        Self {
            names,
            owned,
            commit,
            undo: vec![],
            finish: vec![],
            done: 0,
        }
    }

    pub(crate) fn undo(mut self, undo: Vec<Step>) -> Self {
        self.undo = undo;
        self
    }

    pub(crate) fn finish(mut self, finish: Vec<Vec<Step>>) -> Self {
        self.finish = finish;
        self
    }
}

pub(crate) struct Journal<P: ServerPlatform> {
    pub(super) db: Arc<DbImpl<ServerStorage<P>>>,
}

impl<P: ServerPlatform> Clone for Journal<P> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
        }
    }
}

impl<P: ServerPlatform> Journal<P> {
    pub(crate) fn new(platform: Arc<P>, path: &str, storage: StorageConfig) -> ServerResult<Self> {
        let db = DbImpl::with_data(ServerStorage::with_platform(platform, path)?)?;
        db.set_storage_config(StorageConfig {
            sync_mode: SyncMode::Commit,
            memory_limit: None,
            ..storage
        });
        Ok(Self { db: Arc::new(db) })
    }

    pub(crate) fn begin(&self, record: &Record) -> ServerResult<u64> {
        let id = self.db.transaction_mut(|t| {
            t.exec_mut(
                QueryBuilder::insert()
                    .nodes()
                    .values([[(RECORD, record.serialize()).into()]])
                    .query(),
            )
        })?;
        Ok(id.elements[0].id.0 as u64)
    }

    pub(crate) fn save(&self, id: u64, record: &Record) -> ServerResult {
        self.db.transaction_mut(|t| {
            t.exec_mut(
                QueryBuilder::insert()
                    .values([[(RECORD, record.serialize()).into()]])
                    .ids(id as i64)
                    .query(),
            )
        })?;
        Ok(())
    }

    pub(crate) fn end(&self, id: u64) -> ServerResult {
        self.db
            .transaction_mut(|t| t.exec_mut(QueryBuilder::remove().ids(id as i64).query()))?;
        Ok(())
    }

    pub(crate) fn pending(&self) -> ServerResult<Vec<(u64, Record)>> {
        let records = self.db.transaction_mut(|t| {
            t.exec(
                QueryBuilder::select()
                    .ids(
                        QueryBuilder::search()
                            .elements()
                            .where_()
                            .keys(RECORD)
                            .query(),
                    )
                    .query(),
            )
        })?;
        let mut pending = vec![];
        for element in records.elements {
            let record = element
                .values
                .first()
                .and_then(|kv| Record::deserialize(kv.value.bytes().ok()?).ok())
                .ok_or_else(|| storage_error("invalid journal record"))?;
            pending.push((element.id.0 as u64, record));
        }
        pending.sort_by_key(|(id, _)| *id);
        Ok(pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::Fs;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;

    const FILE: &str = "/journal";

    fn journal() -> Journal<TestPlatform> {
        Journal::new(Arc::new(test_platform()), FILE, StorageConfig::default()).unwrap()
    }

    fn record() -> Record {
        Record::new(
            vec![DbName::new("alice", "db")],
            true,
            Commit::Converted(DbName::new("alice", "db"), DbKind::File),
        )
        .undo(vec![Step::Remove("/a".to_string())])
        .finish(vec![vec![
            Step::Move("/a".to_string(), "/b".to_string()),
            Step::MoveFile("/a".to_string(), "/b".to_string()),
            Step::RemoveFile("/a".to_string()),
            Step::SyncAudit("/a".to_string(), "/b".to_string()),
            Step::TrimAudit("/a".to_string(), 1),
            Step::Stamp(DbName::new("alice", "db"), DbKind::Memory, 2),
            Step::ReplaceServer("/a".to_string()),
        ]])
    }

    mod record {
        use super::*;

        #[test]
        fn record_clone_should_be_equal_and_printable() {
            // GIVEN
            let commits = [
                Commit::Record(true),
                Commit::Added(DbName::new("alice", "db")),
                Commit::Deleted(DbName::new("alice", "db")),
                Commit::UserDeleted("alice".to_string()),
            ];

            // WHEN
            let cloned = record().clone();

            // THEN
            assert_eq!(cloned, record());
            assert!(format!("{cloned:?}").contains("ReplaceServer"));
            for commit in commits {
                assert_eq!(commit.clone(), commit);
                assert!(!format!("{commit:?}").is_empty());
            }
        }

        #[test]
        fn record_serialize_should_roundtrip_and_reject_truncation() {
            // GIVEN
            let records = [
                record(),
                Record::new(vec![], false, Commit::Record(true)),
                Record::new(vec![], false, Commit::Added(DbName::new("a", "b"))),
                Record::new(vec![], false, Commit::Deleted(DbName::new("a", "b"))),
                Record::new(vec![], false, Commit::UserDeleted("a".to_string())),
            ];

            for record in records {
                // WHEN
                let bytes = record.serialize();

                // THEN
                assert_eq!(bytes.len() as u64, record.serialized_size());
                assert_eq!(Record::deserialize(&bytes).unwrap(), record);
                for len in 0..bytes.len() {
                    assert!(Record::deserialize(&bytes[..len]).is_err(), "{len}");
                }
            }
            assert!(Commit::deserialize(&[9]).is_err());
            assert!(Step::deserialize(&[9]).is_err());
        }
    }

    mod journal {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_with_an_unopenable_file_should_fail() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform
                    .fs
                    .set_io_error(FsOp::Open, FILE, std::io::ErrorKind::PermissionDenied);

                // WHEN
                let journal = Journal::new(platform, FILE, StorageConfig::default());

                // THEN
                assert!(journal.is_err());
            }

            #[test]
            fn new_with_invalid_contents_should_fail() {
                // GIVEN
                let platform = Arc::new(test_platform());
                platform.fs.write(FILE, "invalid journal contents").unwrap();

                // WHEN
                let journal = Journal::new(platform, FILE, StorageConfig::default());

                // THEN
                assert!(journal.is_err());
            }
        }

        mod pending {
            use super::*;

            #[test]
            fn pending_should_be_the_saved_records_until_ended() {
                // GIVEN
                let journal = journal();
                let first = journal.begin(&record()).unwrap();
                let second = journal
                    .begin(&Record::new(vec![], false, Commit::Record(false)))
                    .unwrap();
                let mut saved = record();
                saved.done = 1;

                // WHEN
                journal.save(first, &saved).unwrap();
                journal.end(second).unwrap();

                // THEN
                assert_eq!(journal.pending().unwrap(), vec![(first, saved)]);
            }

            #[test]
            fn pending_after_a_failed_write_should_fail_until_the_fault_clears() {
                // GIVEN
                let platform = Arc::new(test_platform());
                let journal =
                    Journal::new(platform.clone(), FILE, StorageConfig::default()).unwrap();
                let id = journal.begin(&record()).unwrap();
                platform
                    .fs
                    .set_io_error(FsOp::Write, FILE, std::io::ErrorKind::Other);
                assert!(journal.begin(&record()).is_err());

                // WHEN
                let pending = journal.pending();

                // THEN
                assert!(pending.is_err());
                platform.fs.clear_faults();
                assert_eq!(journal.pending().unwrap(), vec![(id, record())]);
            }

            #[test]
            fn pending_with_a_malformed_record_should_fail() {
                // GIVEN
                let journal = journal();
                journal
                    .db
                    .exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .values([[(RECORD, 1).into()]])
                            .query(),
                    )
                    .unwrap();

                // WHEN
                let pending = journal.pending();

                // THEN
                assert_eq!(
                    pending.unwrap_err().description,
                    "storage error: invalid journal record"
                );
            }
        }
    }
}
