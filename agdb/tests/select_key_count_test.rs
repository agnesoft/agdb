mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::QueryBuilder;
use test_db::TestDb;

mod select_key_count_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_ids_should_return_key_counts() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases("alias")
                        .values([[
                            ("key", 100).into(),
                            (1, "value").into(),
                            (vec![1.1_f64], 1).into(),
                        ]])
                        .query(),
                    1,
                );
                db.exec_count_elements(
                    QueryBuilder::select().key_count().ids("alias").query(),
                    3,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![("key_count", 3_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_no_keys_should_return_zero_count() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                db.exec_count_elements(
                    QueryBuilder::select().key_count().ids("alias").query(),
                    0,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![("key_count", 0_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_search_should_return_key_counts_of_found_elements() {
                let db = TestDb::new();

                let values = vec![
                    ("key1", 1).into(),
                    ("key2", 10).into(),
                    ("key3", 100).into(),
                ];

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .count(5)
                        .values_uniform(values.clone())
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .values_uniform(values)
                        .query(),
                    2,
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .key_count()
                        .ids(QueryBuilder::search().from(3).query())
                        .query(),
                    9,
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("key_count", 3_u64).into()],
                        },
                        DbElement {
                            id: DbId(-2),
                            from: DbId(3),
                            to: DbId(5),
                            values: vec![("key_count", 3_u64).into()],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("key_count", 3_u64).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_alt_should_return_key_counts_of_found_elements() {
                let db = TestDb::new();

                let values = vec![
                    ("key1", 1).into(),
                    ("key2", 10).into(),
                    ("key3", 100).into(),
                ];

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .count(5)
                        .values_uniform(values.clone())
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .values_uniform(values)
                        .query(),
                    2,
                );

                db.exec_count_elements(
                    QueryBuilder::select().key_count().search().from(3).query(),
                    9,
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("key_count", 3_u64).into()],
                        },
                        DbElement {
                            id: DbId(-2),
                            from: DbId(3),
                            to: DbId(5),
                            values: vec![("key_count", 3_u64).into()],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("key_count", 3_u64).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_missing_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().key_count().ids(1).query(),
                    "Id '1' not found",
                );
            }

            #[test]
            fn process_missing_alias_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().key_count().ids("missing").query(),
                    "Alias 'missing' not found",
                );
            }

            #[test]
            fn process_zero_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().key_count().ids(0).query(),
                    "Id '0' not found",
                );
            }
        }
    }
}
