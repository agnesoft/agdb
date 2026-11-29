mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::DbValue;
use agdb::QueryBuilder;
use test_db::TestDb;

mod select_values_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_ids_should_return_requested_values() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2"])
                        .values([
                            [
                                ("key", "value").into(),
                                ("key2", "value2").into(),
                                ("key3", "value3").into(),
                            ],
                            [
                                ("key", "value4").into(),
                                ("key2", "value5").into(),
                                ("key3", "value6").into(),
                            ],
                        ])
                        .query(),
                    2,
                );
                db.exec_elements(
                    QueryBuilder::select()
                        .values(["key", "key2"])
                        .ids(["alias1", "alias2"])
                        .query(),
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", "value").into(), ("key2", "value2").into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("key", "value4").into(), ("key2", "value5").into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_missing_key_should_return_error() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2"])
                        .values([
                            vec![
                                ("key", "value").into(),
                                ("key2", "value2").into(),
                                ("key3", "value3").into(),
                            ],
                            vec![("key", "value4").into()],
                        ])
                        .query(),
                    2,
                );
                db.exec_error(
                    QueryBuilder::select()
                        .values(["key", "key2"])
                        .ids(["alias1", "alias2"])
                        .query(),
                    "Key 'key2' for id '2' not found",
                );
            }

            #[test]
            fn process_search_should_return_values_of_found_elements() {
                let db = TestDb::new();

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .count(5)
                        .values_uniform([
                            ("key1", 1).into(),
                            ("key2", 10).into(),
                            ("key3", 100).into(),
                        ])
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .query(),
                    2,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .values("key2")
                        .ids(QueryBuilder::search().from(3).query())
                        .query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("key2", 10).into()],
                        },
                        DbElement {
                            id: DbId(-2),
                            from: DbId(3),
                            to: DbId(5),
                            values: vec![],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("key2", 10).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_alt_should_return_values_of_found_elements() {
                let db = TestDb::new();

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .count(5)
                        .values_uniform([
                            ("key1", 1).into(),
                            ("key2", 10).into(),
                            ("key3", 100).into(),
                        ])
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .query(),
                    2,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .values("key2")
                        .search()
                        .from(3)
                        .query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("key2", 10).into()],
                        },
                        DbElement {
                            id: DbId(-2),
                            from: DbId(3),
                            to: DbId(5),
                            values: vec![],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("key2", 10).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_vec_db_value_should_return_vec_db_value() {
                let db = TestDb::new();
                let items = DbValue::VecDbValue(vec![
                    DbValue::I64(1),
                    DbValue::String("hello".to_string()),
                    DbValue::U64(42),
                ]);
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1"])
                        .values([[("name", "test").into(), ("items", items.clone()).into()]])
                        .query(),
                    1,
                );
                db.exec_elements(
                    QueryBuilder::select()
                        .values(["items"])
                        .ids(["alias1"])
                        .query(),
                    &[DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![("items", items).into()],
                    }],
                );
            }
        }
    }
}
