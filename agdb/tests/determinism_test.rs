mod test_db;

use agdb::DbImpl;
use agdb::DbKeyValue;
use agdb::DbValue;
use agdb::FileStorage;
use agdb::FileStorageMemoryMapped;
use agdb::MemoryStorage;
use agdb::QueryBuilder;
use agdb::StorageData;
use test_db::TestFile;

const STEPS: u64 = 300;

fn key_values(step: u64) -> Vec<DbKeyValue> {
    (0..40)
        .map(|i| {
            let key: DbValue = match i % 4 {
                0 => format!("key{}", (step * 7 + i) % 23).into(),
                1 => ((step + i) % 17).into(),
                2 => vec![step % 5, i % 3].into(),
                _ => (((step * i) % 11) as f64 / 3.0).into(),
            };
            let value: DbValue = match (step + i) % 3 {
                0 => format!("value{step}_{i}").into(),
                1 => (step as i64 - i as i64).into(),
                _ => vec![format!("{i}"), format!("{step}")].into(),
            };
            (key, value).into()
        })
        .collect()
}

fn apply<S: StorageData>(db: &mut DbImpl<S>, step: u64) -> String {
    let inserted = 2 * (step.div_ceil(10) + (step + 4) / 10);
    let node = |offset: u64| ((step * 13 + offset * 7) % inserted.max(1)) as i64 + 1;
    let result = match step % 10 {
        0 | 5 => db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([key_values(step), key_values(step + 1)])
                .query(),
        ),
        1 => db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from([node(1), node(2)])
                .to([node(3), node(4)])
                .each()
                .values_uniform(key_values(step))
                .query(),
        ),
        2 => db.exec_mut(
            QueryBuilder::insert()
                .values_uniform(key_values(step + 3))
                .ids([node(5), node(6)])
                .query(),
        ),
        3 => db.exec_mut(
            QueryBuilder::insert()
                .aliases([format!("alias{}", step % 29)])
                .ids(node(7))
                .query(),
        ),
        4 => db.exec_mut(
            QueryBuilder::insert()
                .index(format!("key{}", step % 23))
                .query(),
        ),
        6 => db.exec_mut(
            QueryBuilder::remove()
                .values(
                    key_values(step)
                        .into_iter()
                        .map(|kv| kv.key)
                        .take(15)
                        .collect::<Vec<_>>(),
                )
                .ids(node(8))
                .query(),
        ),
        7 => db.exec_mut(QueryBuilder::remove().ids(node(9)).query()),
        8 => db.exec_mut(
            QueryBuilder::remove()
                .aliases([format!("alias{}", (step + 10) % 29)])
                .query(),
        ),
        _ => db.exec_mut(
            QueryBuilder::remove()
                .index(format!("key{}", (step + 5) % 23))
                .query(),
        ),
    };

    format!("{result:?}")
}

fn bytes<S: StorageData>(db: &DbImpl<S>, file: &TestFile) -> Vec<u8> {
    db.backup(file.file_name()).unwrap();
    std::fs::read(file.file_name()).unwrap()
}

fn replay<S: StorageData>(backend: &str) {
    // GIVEN
    let files = [
        TestFile::from(format!("./determinism_test.rs.{backend}.0.testfile")),
        TestFile::from(format!("./determinism_test.rs.{backend}.1.testfile")),
    ];
    let backups = [
        TestFile::from(format!("./determinism_test.rs.{backend}.0.backup.testfile")),
        TestFile::from(format!("./determinism_test.rs.{backend}.1.backup.testfile")),
    ];
    let mut dbs = files
        .each_ref()
        .map(|file| DbImpl::<S>::new(file.file_name()).unwrap());
    let mut failed = 0;

    for step in 0..STEPS {
        // WHEN
        let results = dbs.each_mut().map(|db| apply(db, step));

        // THEN
        assert_eq!(results[0], results[1], "{backend}: step {step}");
        failed += u64::from(results[0].starts_with("Err"));
        if step % 25 == 24 {
            assert!(
                bytes(&dbs[0], &backups[0]) == bytes(&dbs[1], &backups[1]),
                "{backend}: the storage diverged at step {step}"
            );
        }
    }

    assert!(
        failed < STEPS / 4,
        "{backend}: {failed} of {STEPS} steps failed"
    );
    for db in &dbs {
        db.optimize_storage().unwrap();
    }
    assert!(
        bytes(&dbs[0], &backups[0]) == bytes(&dbs[1], &backups[1]),
        "{backend}: the optimized storage diverged"
    );
}

mod db_impl {
    use super::*;

    mod exec_mut {
        use super::*;

        #[test]
        fn exec_mut_of_the_same_queries_should_write_identical_storage() {
            replay::<MemoryStorage>("memory");
            replay::<FileStorageMemoryMapped>("mapped");
            replay::<FileStorage>("file");
        }
    }
}
