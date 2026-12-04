//! The log store in an agdb database, the production log.
//!
//! Each entry is a node with the alias `e<index>` holding its term, its serialized payload and
//! abandons and the serialized size of the entry, so ids and sizes are read without the payloads.
//! The node `log` holds the state: the term and vote and the first and last entry, the first being
//! the prune or snapshot boundary. Every write, a whole group committed batch of the writer, is one
//! database transaction, atomic and as durable as the sync mode of the storage makes it.
//!
//! The database can be on any agdb storage, e.g. a file through agplatform or memory. Clones share
//! the database. Reads run in batches beside the writer. A database without a log gets one; a
//! corrupted log, e.g. a missing entry or state value or a payload of the wrong type, fails as a
//! storage error, never as a panic.

use crate::cluster::log_store::Data;
use crate::cluster::log_store::HardState;
use crate::cluster::log_store::LogOp;
use crate::cluster::log_store::LogState;
use crate::cluster::log_store::LogStore;
use crate::cluster::log_store::StoreError;
use crate::cluster::log_store::apply_ops;
use crate::cluster::message::Abandon;
use crate::cluster::message::Entry;
use crate::cluster::message::LogId;
use crate::cluster::message::Payload;
use crate::cluster::message::SizedId;
use agdb::AgdbSerialize;
use agdb::DbError;
use agdb::DbImpl;
use agdb::DbKeyValue;
use agdb::DbValue;
use agdb::QueryBuilder;
use agdb::QueryId;
use agdb::QueryMut;
use agdb::QueryResult;
use agdb::StorageData;
use agdb::Transaction;
use agdb::TransactionMut;
use std::marker::PhantomData;
use std::sync::Arc;

const META: &str = "log";
const TERM: &str = "term";
const VOTED: &str = "voted";
const FIRST_INDEX: &str = "first_index";
const FIRST_TERM: &str = "first_term";
const LAST_INDEX: &str = "last_index";
const LAST_TERM: &str = "last_term";
const STATE: [&str; 6] = [TERM, VOTED, FIRST_INDEX, FIRST_TERM, LAST_INDEX, LAST_TERM];
const NO_VOTE: u64 = u64::MAX;
const ENTRY_TERM: &str = "t";
const ENTRY_PAYLOAD: &str = "p";
const ENTRY_SIZE: &str = "s";
const ENTRY_ABANDONS: &str = "a";
const READ_BATCH: u64 = 64;

pub struct AgdbLog<T, R, S: StorageData> {
    db: Arc<DbImpl<S>>,
    data: PhantomData<fn() -> (T, R)>,
}

impl<T, R, S: StorageData> Clone for AgdbLog<T, R, S> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            data: PhantomData,
        }
    }
}

impl<T: Data, R: Data, S: StorageData> AgdbLog<T, R, S> {
    pub fn database(&self) -> &DbImpl<S> {
        &self.db
    }

    pub fn new(db: DbImpl<S>) -> Result<Self, StoreError> {
        db.transaction_mut(|t| match t.exec(QueryBuilder::select().ids(META).query()) {
            Ok(_) => Ok(()),
            Err(_) => exec(
                t,
                QueryBuilder::insert()
                    .nodes()
                    .aliases(META)
                    .values([state_values(&LogState::default())])
                    .query(),
            ),
        })?;

        Ok(Self {
            db: Arc::new(db),
            data: PhantomData,
        })
    }
}

fn alias(index: u64) -> QueryId {
    QueryId::from(format!("e{index}"))
}

fn aliases(from: u64, to: u64) -> Vec<QueryId> {
    (from..=to).map(alias).collect()
}

fn exec<S: StorageData>(t: &mut TransactionMut<S>, query: impl QueryMut) -> Result<(), StoreError> {
    t.exec_mut(query).map(|_| ()).map_err(StoreError::from)
}

fn value<'a>(values: &'a [DbKeyValue], key: &str) -> Result<&'a DbValue, StoreError> {
    values
        .iter()
        .find(|kv| kv.key.string().is_ok_and(|k| k == key))
        .map(|kv| &kv.value)
        .ok_or_else(|| StoreError::Storage(format!("log value '{key}' not found")))
}

fn u64_value(values: &[DbKeyValue], key: &str) -> Result<u64, StoreError> {
    value(values, key)?.to_u64().map_err(StoreError::from)
}

fn state_values(state: &LogState) -> Vec<DbKeyValue> {
    let voted = state.hard.voted_for.unwrap_or(NO_VOTE);
    let values = [
        state.hard.term,
        voted,
        state.first.index,
        state.first.term,
        state.last.index,
        state.last.term,
    ];
    STATE
        .into_iter()
        .zip(values)
        .map(DbKeyValue::from)
        .collect()
}

fn read_state(meta: Result<QueryResult, DbError>) -> Result<LogState, StoreError> {
    let meta = meta?;
    let values = STATE
        .iter()
        .map(|key| u64_value(&meta.elements[0].values, key))
        .collect::<Result<Vec<u64>, StoreError>>()?;

    Ok(LogState {
        hard: HardState {
            term: values[0],
            voted_for: (values[1] != NO_VOTE).then_some(values[1]),
        },
        first: LogId {
            index: values[2],
            term: values[3],
        },
        last: LogId {
            index: values[4],
            term: values[5],
        },
    })
}

fn read_entry<T: Data, R: Data>(
    id: LogId,
    values: &[DbKeyValue],
) -> Result<Entry<T, R>, StoreError> {
    let payload = value(values, ENTRY_PAYLOAD)?.bytes()?;
    let abandons = value(values, ENTRY_ABANDONS)?.bytes()?;

    Ok(Entry {
        index: id.index,
        term: id.term,
        payload: Payload::<T>::deserialize(payload)?,
        abandons: Vec::<Abandon<R>>::deserialize(abandons)?,
    })
}

fn read_ids<S: StorageData>(
    t: &Transaction<S>,
    from: u64,
    to: u64,
) -> Result<Vec<SizedId>, StoreError> {
    t.exec(
        QueryBuilder::select()
            .values([ENTRY_TERM, ENTRY_SIZE])
            .ids(aliases(from, to))
            .query(),
    )?
    .elements
    .iter()
    .zip(from..)
    .map(|(element, index)| {
        let values = [ENTRY_TERM, ENTRY_SIZE]
            .iter()
            .map(|key| u64_value(&element.values, key))
            .collect::<Result<Vec<u64>, StoreError>>()?;

        Ok(SizedId {
            id: LogId {
                index,
                term: values[0],
            },
            size: values[1],
        })
    })
    .collect()
}

fn held_to<S: StorageData>(t: &Transaction<S>, from: u64, to: u64) -> Result<u64, StoreError> {
    let state = read_state(t.exec(QueryBuilder::select().ids(META).query()))?;

    if from <= state.first.index {
        return Err(StoreError::Compacted);
    }

    Ok(to.min(state.last.index))
}

fn remove_range<S: StorageData>(
    t: &mut TransactionMut<S>,
    from: u64,
    to: u64,
) -> Result<(), StoreError> {
    (from..=to)
        .step_by(READ_BATCH as usize)
        .try_for_each(|start| {
            let end = to.min(start + READ_BATCH - 1);
            exec(t, QueryBuilder::remove().ids(aliases(start, end)).query())
        })
}

impl<T: Data, R: Data, S: StorageData + Send + Sync + 'static> LogStore<T, R> for AgdbLog<T, R, S> {
    fn state(&self) -> Result<LogState, StoreError> {
        self.db
            .transaction(|t| read_state(t.exec(QueryBuilder::select().ids(META).query())))
    }

    fn entries(&self, from: u64, to: u64, max_size: u64) -> Result<Vec<Entry<T, R>>, StoreError> {
        self.db.transaction(|t| {
            let to = held_to(t, from, to)?;
            let mut ids = vec![];
            let mut size = 0;

            'ids: while from + (ids.len() as u64) <= to {
                let batch_from = from + ids.len() as u64;

                for id in read_ids(t, batch_from, to.min(batch_from + READ_BATCH - 1))? {
                    size += id.size;

                    if size > max_size && !ids.is_empty() {
                        break 'ids;
                    }

                    ids.push(id);
                }
            }

            ids.chunks(READ_BATCH as usize)
                .map(|batch| {
                    let (first, last) = (batch[0].id.index, batch[batch.len() - 1].id.index);
                    t.exec(QueryBuilder::select().ids(aliases(first, last)).query())
                        .map_err(StoreError::from)
                        .and_then(|selected| {
                            selected
                                .elements
                                .iter()
                                .zip(batch)
                                .map(|(element, id)| read_entry(id.id, &element.values))
                                .collect::<Result<Vec<Entry<T, R>>, StoreError>>()
                        })
                })
                .collect::<Result<Vec<Vec<Entry<T, R>>>, StoreError>>()
                .map(|batches| batches.into_iter().flatten().collect())
        })
    }

    fn ids(&self, from: u64, to: u64) -> Result<Vec<SizedId>, StoreError> {
        self.db.transaction(|t| {
            let to = held_to(t, from, to)?;
            let mut ids = vec![];
            let mut batch_from = from;

            while batch_from <= to {
                let batch_to = to.min(batch_from + READ_BATCH - 1);
                ids.extend(read_ids(t, batch_from, batch_to)?);
                batch_from = batch_to + 1;
            }

            Ok(ids)
        })
    }

    fn write(&self, ops: &[LogOp<T, R>]) -> Result<(), StoreError> {
        self.db.transaction_mut(|t| {
            let state = read_state(t.exec(QueryBuilder::select().ids(META).query()))?;
            let after = apply_ops(state, ops, |index| {
                let result = t.exec(
                    QueryBuilder::select()
                        .values([ENTRY_TERM])
                        .ids(alias(index))
                        .query(),
                )?;
                u64_value(&result.elements[0].values, ENTRY_TERM)
            })?;
            let mut first = state.first.index;
            let mut last = state.last.index;

            ops.iter()
                .try_for_each(|op| match op {
                    LogOp::Hard(_) => Ok(()),
                    LogOp::Truncate { after } => {
                        let to = last;
                        last = last.min(*after);
                        remove_range(t, after + 1, to)
                    }
                    LogOp::Append(entries) => {
                        last = entries.last().map_or(last, |e| e.index);
                        exec(
                            t,
                            QueryBuilder::insert()
                                .nodes()
                                .aliases(
                                    entries
                                        .iter()
                                        .map(|e| format!("e{}", e.index))
                                        .collect::<Vec<String>>(),
                                )
                                .values(
                                    entries
                                        .iter()
                                        .map(|e| {
                                            vec![
                                                (ENTRY_TERM, e.term).into(),
                                                (ENTRY_PAYLOAD, e.payload.serialize()).into(),
                                                (ENTRY_ABANDONS, e.abandons.serialize()).into(),
                                                (ENTRY_SIZE, e.serialized_size()).into(),
                                            ]
                                        })
                                        .collect::<Vec<Vec<DbKeyValue>>>(),
                                )
                                .query(),
                        )
                    }
                    LogOp::Prune { to } => {
                        let from = first + 1;
                        first = first.max(to.index);
                        remove_range(t, from, first)
                    }
                    LogOp::Reset { to } => {
                        let (from, until) = (first + 1, last);
                        first = to.index;
                        last = to.index;
                        remove_range(t, from, until)
                    }
                })
                .and_then(|()| {
                    exec(
                        t,
                        QueryBuilder::insert()
                            .values([state_values(&after)])
                            .ids(META)
                            .query(),
                    )
                })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::log_store::tests::entries;
    use agdb::FileStorageImpl;
    use agdb::MemoryStorageImpl;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;

    type FileLog = AgdbLog<u64, u64, FileStorageImpl<TestPlatform>>;
    type MemoryLog = AgdbLog<u64, u64, MemoryStorageImpl<TestPlatform>>;
    type Corruption = fn(&MemoryLog);

    fn exec_mut(log: &MemoryLog, query: impl QueryMut) {
        log.db.exec_mut(query).unwrap();
    }

    fn corrupted(corruption: Corruption) -> MemoryLog {
        let log = memory_log();
        log.write(&[LogOp::Append(entries(1, 4, 1))]).unwrap();
        corruption(&log);
        log
    }

    fn without_the_log_node(log: &MemoryLog) {
        exec_mut(log, QueryBuilder::remove().ids(META).query());
    }

    fn without_an_entry(log: &MemoryLog) {
        exec_mut(log, QueryBuilder::remove().ids("e3").query());
    }

    fn without_a_size(log: &MemoryLog) {
        exec_mut(
            log,
            QueryBuilder::remove()
                .values([ENTRY_SIZE])
                .ids("e3")
                .query(),
        );
    }

    fn with_a_size_of_the_wrong_type(log: &MemoryLog) {
        exec_mut(
            log,
            QueryBuilder::insert()
                .values([[(ENTRY_SIZE, "large").into()]])
                .ids("e3")
                .query(),
        );
    }

    fn with_a_payload_of_the_wrong_type(log: &MemoryLog) {
        exec_mut(
            log,
            QueryBuilder::insert()
                .values([[(ENTRY_PAYLOAD, 1_u64).into()]])
                .ids("e3")
                .query(),
        );
    }

    fn memory_log() -> MemoryLog {
        let platform = Arc::new(TestPlatform::default());
        AgdbLog::new(
            DbImpl::with_data(MemoryStorageImpl::with_platform(platform, "log").unwrap()).unwrap(),
        )
        .unwrap()
    }

    fn file_log(platform: &Arc<TestPlatform>) -> Result<FileLog, StoreError> {
        let db = DbImpl::with_data(FileStorageImpl::with_platform(
            platform.clone(),
            "log.agdb",
        )?)?;
        db.set_sync_mode(agdb::SyncMode::Commit);
        AgdbLog::new(db)
    }

    mod agdb_log {
        use super::*;

        #[test]
        fn agdb_log_should_keep_the_log_across_a_reopen() {
            // GIVEN
            let platform = Arc::new(TestPlatform::default());
            let log = file_log(&platform).unwrap();
            let hard = HardState {
                term: 2,
                voted_for: Some(1),
            };
            log.write(&[
                LogOp::Hard(hard),
                LogOp::Append(entries(1, 4, 2)),
                LogOp::Prune {
                    to: LogId { index: 1, term: 2 },
                },
            ])
            .unwrap();
            drop(log);

            // WHEN
            let log = file_log(&platform).unwrap();

            // THEN
            assert_eq!(
                log.state(),
                Ok(LogState {
                    hard,
                    first: LogId { index: 1, term: 2 },
                    last: LogId { index: 4, term: 2 },
                })
            );
            assert_eq!(log.entries(2, 4, u64::MAX), Ok(entries(2, 4, 2)));
        }

        #[test]
        fn agdb_log_crashing_at_any_write_should_keep_the_old_or_the_new_log() {
            let mut failed_at = 0;

            loop {
                // GIVEN
                let platform = Arc::new(TestPlatform::default());
                let log = file_log(&platform).unwrap();
                log.write(&[LogOp::Append(entries(1, 3, 1))]).unwrap();
                let old = (log.state().unwrap(), log.entries(1, 3, u64::MAX).unwrap());
                let mut results = vec![None; failed_at];
                results.push(Some(std::io::ErrorKind::Other));
                platform.fs.set_io_errors(FsOp::Write, "", results);

                // WHEN
                let result = log.write(&[
                    LogOp::Hard(HardState {
                        term: 2,
                        voted_for: Some(0),
                    }),
                    LogOp::Truncate { after: 1 },
                    LogOp::Append(entries(2, 5, 2)),
                ]);
                drop(log);
                platform.fs.clear_faults();
                platform.fs.crash();

                // THEN
                let log = file_log(&platform).unwrap();
                let state = log.state().unwrap();
                let held = log.entries(1, 5, u64::MAX).unwrap();

                if result.is_ok() {
                    let new = [entries(1, 1, 1), entries(2, 5, 2)].concat();
                    assert!(
                        (state, held.clone()) == old || held == new,
                        "write {failed_at}: {state:?} {held:?}"
                    );
                    break;
                }

                assert_eq!((state, held), old, "write {failed_at}");
                failed_at += 1;
            }

            assert!(failed_at > 0);
        }

        mod clone {
            use super::*;

            #[test]
            fn clone_should_share_the_log() {
                // GIVEN
                let log = memory_log();

                // WHEN
                log.clone()
                    .write(&[LogOp::Append(entries(1, 2, 1))])
                    .unwrap();

                // THEN
                assert_eq!(log.entries(1, 2, u64::MAX), Ok(entries(1, 2, 1)));
            }
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_create_the_log_node() {
                // WHEN
                let log = memory_log();

                // THEN
                let result = log.db.exec(QueryBuilder::select().ids(META).query());
                assert_eq!(result.unwrap().elements.len(), 1);
            }

            #[test]
            fn new_failing_at_any_write_should_fail_or_open_an_empty_log() {
                let mut failed_at = 0;

                loop {
                    // GIVEN
                    let platform = Arc::new(TestPlatform::default());
                    let mut results = vec![None; failed_at];
                    results.push(Some(std::io::ErrorKind::Other));
                    platform.fs.set_io_errors(FsOp::Write, "", results);

                    // WHEN
                    let result = file_log(&platform);

                    // THEN
                    if let Ok(log) = result {
                        assert_eq!(log.state(), Ok(LogState::default()));
                        break;
                    }

                    assert!(matches!(result, Err(StoreError::Storage(_))));
                    failed_at += 1;
                }

                assert!(failed_at > 1);
            }

            #[test]
            fn new_failing_storage_should_fail() {
                // GIVEN
                let platform = Arc::new(TestPlatform::default());
                platform
                    .fs
                    .set_io_error(FsOp::Write, "", std::io::ErrorKind::Other);

                // WHEN
                let result = file_log(&platform);

                // THEN
                assert!(matches!(result, Err(StoreError::Storage(_))));
            }

            #[test]
            fn new_failing_to_open_the_file_should_fail() {
                // GIVEN
                let platform = Arc::new(TestPlatform::default());
                platform
                    .fs
                    .set_io_error(FsOp::Open, "", std::io::ErrorKind::Other);

                // WHEN
                let result = file_log(&platform);

                // THEN
                assert!(matches!(result, Err(StoreError::Storage(_))));
            }
        }

        mod log_store {
            use super::*;
            use crate::cluster::log_store::tests::log_store as case;

            mod state {
                use super::*;

                #[test]
                fn state_of_an_empty_log_should_be_default() {
                    case::state::state_of_an_empty_log_should_be_default(memory_log());
                }

                #[test]
                fn state_without_the_log_node_should_fail() {
                    // GIVEN
                    let log = corrupted(without_the_log_node);

                    // WHEN
                    let result = log.state();

                    // THEN
                    assert!(matches!(result, Err(StoreError::Storage(_))));
                }

                #[test]
                fn state_with_a_corrupted_value_should_fail() {
                    // GIVEN
                    let log = memory_log();
                    log.db
                        .exec_mut(QueryBuilder::remove().values([TERM]).ids(META).query())
                        .unwrap();

                    // WHEN
                    let result = log.state();

                    // THEN
                    assert_eq!(
                        result,
                        Err(StoreError::Storage(
                            "log value 'term' not found".to_string()
                        ))
                    );
                }
            }

            mod entries {
                use super::*;

                #[test]
                fn entries_should_return_the_range() {
                    case::entries::entries_should_return_the_range(memory_log());
                }

                #[test]
                fn entries_should_stop_at_the_last_entry() {
                    case::entries::entries_should_stop_at_the_last_entry(memory_log());
                }

                #[test]
                fn entries_should_fit_the_max_size_but_return_at_least_one() {
                    case::entries::entries_should_fit_the_max_size_but_return_at_least_one(
                        memory_log(),
                    );
                }

                #[test]
                fn entries_after_the_last_should_be_empty() {
                    case::entries::entries_after_the_last_should_be_empty(memory_log());
                }

                #[test]
                fn entries_of_an_empty_range_should_be_empty() {
                    case::entries::entries_of_an_empty_range_should_be_empty(memory_log());
                }

                #[test]
                fn entries_pruned_should_be_compacted() {
                    case::entries::entries_pruned_should_be_compacted(memory_log());
                }

                #[test]
                fn entries_of_a_corrupted_log_should_fail() {
                    let corruptions: [Corruption; 11] = [
                        without_the_log_node,
                        without_an_entry,
                        without_a_size,
                        with_a_size_of_the_wrong_type,
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::remove()
                                    .values([ENTRY_TERM])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::remove()
                                    .values([ENTRY_PAYLOAD])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::insert()
                                    .values([[(ENTRY_PAYLOAD, 1_u64).into()]])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::insert()
                                    .values([[(ENTRY_PAYLOAD, vec![9_u8; 3]).into()]])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::remove()
                                    .values([ENTRY_ABANDONS])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::insert()
                                    .values([[(ENTRY_ABANDONS, 1_u64).into()]])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::insert()
                                    .values([[(ENTRY_ABANDONS, vec![9_u8; 3]).into()]])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                    ];

                    for (case, corruption) in corruptions.into_iter().enumerate() {
                        // GIVEN
                        let log = corrupted(corruption);

                        // WHEN
                        let result = log.entries(2, 4, u64::MAX);

                        // THEN
                        assert!(
                            matches!(result, Err(StoreError::Storage(_))),
                            "case {case}: {result:?}"
                        );
                    }
                }

                #[test]
                fn entries_should_not_read_the_payloads_past_the_max_size() {
                    // GIVEN
                    let log = corrupted(with_a_payload_of_the_wrong_type);
                    let size = crate::cluster::log_store::tests::entry(1, 1).serialized_size();

                    // WHEN
                    let result = log.entries(1, 4, size * 2);

                    // THEN
                    assert_eq!(result, Ok(entries(1, 2, 1)));
                }

                #[test]
                fn entries_of_more_than_a_read_batch_should_return_all() {
                    // GIVEN
                    let log = memory_log();
                    log.write(&[LogOp::Append(entries(1, READ_BATCH * 2 + 3, 1))])
                        .unwrap();

                    // WHEN
                    let result = log.entries(2, READ_BATCH * 2 + 3, u64::MAX);

                    // THEN
                    assert_eq!(result, Ok(entries(2, READ_BATCH * 2 + 3, 1)));
                }
            }

            mod ids {
                use super::*;

                #[test]
                fn ids_should_return_the_sized_ids_of_the_range() {
                    case::ids::ids_should_return_the_sized_ids_of_the_range(memory_log());
                }

                #[test]
                fn ids_should_stop_at_the_last_entry() {
                    case::ids::ids_should_stop_at_the_last_entry(memory_log());
                }

                #[test]
                fn ids_of_an_empty_range_should_be_empty() {
                    case::ids::ids_of_an_empty_range_should_be_empty(memory_log());
                }

                #[test]
                fn ids_pruned_should_be_compacted() {
                    case::ids::ids_pruned_should_be_compacted(memory_log());
                }

                #[test]
                fn ids_should_not_read_the_payloads() {
                    // GIVEN
                    let log = corrupted(with_a_payload_of_the_wrong_type);

                    // WHEN
                    let result = log.ids(1, 4);

                    // THEN
                    assert_eq!(
                        result,
                        Ok(entries(1, 4, 1).iter().map(Entry::sized_id).collect())
                    );
                }

                #[test]
                fn ids_of_a_corrupted_log_should_fail() {
                    let corruptions: [Corruption; 5] = [
                        without_the_log_node,
                        without_an_entry,
                        without_a_size,
                        with_a_size_of_the_wrong_type,
                        |log| {
                            exec_mut(
                                log,
                                QueryBuilder::remove()
                                    .values([ENTRY_TERM])
                                    .ids("e3")
                                    .query(),
                            )
                        },
                    ];

                    for (case, corruption) in corruptions.into_iter().enumerate() {
                        // GIVEN
                        let log = corrupted(corruption);

                        // WHEN
                        let result = log.ids(2, 4);

                        // THEN
                        assert!(
                            matches!(result, Err(StoreError::Storage(_))),
                            "case {case}: {result:?}"
                        );
                    }
                }

                #[test]
                fn ids_of_more_than_a_read_batch_should_return_all() {
                    // GIVEN
                    let log = memory_log();
                    log.write(&[LogOp::Append(entries(1, READ_BATCH * 2 + 3, 1))])
                        .unwrap();

                    // WHEN
                    let result = log.ids(2, READ_BATCH * 2 + 3);

                    // THEN
                    assert_eq!(
                        result,
                        Ok(entries(2, READ_BATCH * 2 + 3, 1)
                            .iter()
                            .map(Entry::sized_id)
                            .collect())
                    );
                }
            }

            mod write {
                use super::*;

                #[test]
                fn write_of_a_corrupted_log_should_fail() {
                    let corruptions: [Corruption; 2] = [without_the_log_node, without_an_entry];

                    for corruption in corruptions {
                        // GIVEN
                        let log = corrupted(corruption);

                        // WHEN
                        let result = log.write(&[LogOp::Truncate { after: 3 }]);

                        // THEN
                        assert!(matches!(result, Err(StoreError::Storage(_))));
                    }
                }

                #[test]
                fn write_should_store_the_hard_state() {
                    case::write::write_should_store_the_hard_state(memory_log());
                }

                #[test]
                fn write_should_append_after_the_last_entry() {
                    case::write::write_should_append_after_the_last_entry(memory_log());
                }

                #[test]
                fn write_should_truncate_and_append_in_one_write() {
                    case::write::write_should_truncate_and_append_in_one_write(memory_log());
                }

                #[test]
                fn write_truncate_after_the_last_should_keep_the_log() {
                    case::write::write_truncate_after_the_last_should_keep_the_log(memory_log());
                }

                #[test]
                fn write_of_an_empty_append_should_keep_the_log() {
                    case::write::write_of_an_empty_append_should_keep_the_log(memory_log());
                }

                #[test]
                fn write_should_prune_up_to_the_boundary() {
                    case::write::write_should_prune_up_to_the_boundary(memory_log());
                }

                #[test]
                fn write_prune_of_everything_should_keep_the_last_as_first() {
                    case::write::write_prune_of_everything_should_keep_the_last_as_first(
                        memory_log(),
                    );
                }

                #[test]
                fn write_should_reset_to_a_snapshot() {
                    case::write::write_should_reset_to_a_snapshot(memory_log());
                }

                #[test]
                fn write_reset_of_more_than_a_batch_should_remove_every_entry() {
                    // GIVEN
                    let log = memory_log();
                    let last = READ_BATCH * 2 + 1;
                    log.write(&[LogOp::Append(entries(1, last, 1))]).unwrap();

                    // WHEN
                    log.write(&[LogOp::Reset {
                        to: LogId {
                            index: last + 5,
                            term: 2,
                        },
                    }])
                    .unwrap();

                    // THEN
                    let kept = (1..=last)
                        .filter(|index| {
                            log.db
                                .exec(QueryBuilder::select().ids(alias(*index)).query())
                                .is_ok()
                        })
                        .count();
                    assert_eq!(kept, 0);
                }

                #[test]
                fn write_invalid_op_should_write_nothing() {
                    case::write::write_invalid_op_should_write_nothing(memory_log());
                }
            }
        }
    }
}
