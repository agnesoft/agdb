//! The locks of the parts of the user databases. Every part of a database has a fair read-write
//! lock and an operation takes all of its locks at its start in one global order, by database name
//! and then by part, so no two operations wait for each other in a cycle.

use crate::db_files::DbName;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use tokio::sync::OwnedRwLockReadGuard;
use tokio::sync::OwnedRwLockWriteGuard;
use tokio::sync::RwLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Db,
    Audit,
    Backup,
    BackupAudit,
}

pub(crate) const ALL: [Part; 4] = [Part::Db, Part::Audit, Part::Backup, Part::BackupAudit];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mode {
    Read,
    Write,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LockSet(Vec<(DbName, Part, Mode)>);

impl LockSet {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn read(self, name: &DbName, parts: &[Part]) -> Self {
        self.with(name, parts, Mode::Read)
    }

    pub(crate) fn write(self, name: &DbName, parts: &[Part]) -> Self {
        self.with(name, parts, Mode::Write)
    }

    fn with(mut self, name: &DbName, parts: &[Part], mode: Mode) -> Self {
        self.0
            .extend(parts.iter().map(|part| (name.clone(), *part, mode)));
        self
    }

    pub(crate) fn sorted(mut self) -> Vec<(DbName, Part, Mode)> {
        self.0
            .sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)).then(b.2.cmp(&a.2)));
        self.0
            .dedup_by(|later, kept| later.0 == kept.0 && later.1 == kept.1);
        self.0
    }
}

#[derive(Default)]
pub(crate) struct Guards {
    _reads: Vec<OwnedRwLockReadGuard<()>>,
    _writes: Vec<OwnedRwLockWriteGuard<()>>,
}

type PartLocks = Arc<[Arc<RwLock<()>>; 4]>;

#[derive(Default)]
pub(crate) struct LockTable(Mutex<HashMap<DbName, PartLocks>>);

impl LockTable {
    fn parts(&self, name: &DbName) -> PartLocks {
        let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);

        if let Some(parts) = table.get(name) {
            return parts.clone();
        }

        table.entry(name.clone()).or_default().clone()
    }

    pub(crate) async fn acquire(&self, set: LockSet) -> Guards {
        let mut guards = Guards::default();

        for (name, part, mode) in set.sorted() {
            let lock = self.parts(&name)[part as usize].clone();
            match mode {
                Mode::Read => guards._reads.push(lock.read_owned().await),
                Mode::Write => guards._writes.push(lock.write_owned().await),
            }
        }

        guards
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn name(db: &str) -> DbName {
        DbName::new("alice", db)
    }

    async fn blocks(table: &Arc<LockTable>, set: LockSet) -> bool {
        let table = table.clone();
        tokio::time::timeout(Duration::from_millis(20), async move {
            table.acquire(set).await;
        })
        .await
        .is_err()
    }

    mod lock_set {
        use super::*;

        mod sorted {
            use super::*;

            #[test]
            fn sorted_should_order_by_name_then_part_and_keep_the_write_of_a_part() {
                let set = LockSet::new()
                    .read(&name("b"), &[Part::Db])
                    .read(&name("a"), &[Part::Backup, Part::Db])
                    .write(&name("a"), &[Part::Db]);

                assert_eq!(
                    set.sorted(),
                    vec![
                        (name("a"), Part::Db, Mode::Write),
                        (name("a"), Part::Backup, Mode::Read),
                        (name("b"), Part::Db, Mode::Read),
                    ]
                );
            }
        }
    }

    mod lock_table {
        use super::*;

        mod acquire {
            use super::*;

            #[tokio::test]
            async fn acquire_reads_should_share_a_part() {
                let table = Arc::new(LockTable::default());
                let _held = table.acquire(LockSet::new().read(&name("a"), &ALL)).await;

                assert!(!blocks(&table, LockSet::new().read(&name("a"), &ALL)).await);
            }

            #[tokio::test]
            async fn acquire_write_should_exclude_the_part_only() {
                let table = Arc::new(LockTable::default());
                let _held = table
                    .acquire(LockSet::new().write(&name("a"), &[Part::Db]))
                    .await;

                assert!(blocks(&table, LockSet::new().read(&name("a"), &[Part::Db])).await);
                assert!(!blocks(&table, LockSet::new().write(&name("a"), &[Part::Audit])).await);
                assert!(!blocks(&table, LockSet::new().write(&name("b"), &[Part::Db])).await);
            }

            #[tokio::test]
            async fn acquire_should_release_the_parts_when_dropped() {
                let table = Arc::new(LockTable::default());
                let held = table.acquire(LockSet::new().write(&name("a"), &ALL)).await;
                drop(held);

                assert!(!blocks(&table, LockSet::new().write(&name("a"), &ALL)).await);
            }

            #[tokio::test]
            async fn acquire_queued_writer_should_go_before_a_later_reader() {
                let table = Arc::new(LockTable::default());
                let held = table
                    .acquire(LockSet::new().read(&name("a"), &[Part::Db]))
                    .await;
                let writer = tokio::spawn({
                    let table = table.clone();
                    async move {
                        table
                            .acquire(LockSet::new().write(&name("a"), &[Part::Db]))
                            .await;
                    }
                });
                tokio::time::sleep(Duration::from_millis(10)).await;

                assert!(blocks(&table, LockSet::new().read(&name("a"), &[Part::Db])).await);

                drop(held);
                writer.await.unwrap();
            }
        }
    }
}
