mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::DbValue;
use agdb::QueryBuilder;
use test_db::TestDb;

mod select_keys_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_ids_should_return_keys() {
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
                db.exec_elements(
                    QueryBuilder::select().keys().ids("alias").query(),
                    &[DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![
                            ("key", DbValue::None).into(),
                            (1, DbValue::None).into(),
                            (vec![1.1_f64], DbValue::None).into(),
                        ],
                    }],
                );
            }

            #[test]
            fn process_no_keys_should_return_empty_values() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                db.exec_elements(
                    QueryBuilder::select().keys().ids("alias").query(),
                    &[DbElement {
                        id: DbId(1),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![],
                    }],
                );
            }

            #[test]
            fn process_search_should_return_keys_of_found_elements() {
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
                        .keys()
                        .ids(QueryBuilder::search().from(3).query())
                        .query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![
                                ("key1", DbValue::None).into(),
                                ("key2", DbValue::None).into(),
                                ("key3", DbValue::None).into(),
                            ],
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
                            values: vec![
                                ("key1", DbValue::None).into(),
                                ("key2", DbValue::None).into(),
                                ("key3", DbValue::None).into(),
                            ],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_alt_should_return_keys_of_found_elements() {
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
                    QueryBuilder::select().keys().search().from(3).query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![
                                ("key1", DbValue::None).into(),
                                ("key2", DbValue::None).into(),
                                ("key3", DbValue::None).into(),
                            ],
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
                            values: vec![
                                ("key1", DbValue::None).into(),
                                ("key2", DbValue::None).into(),
                                ("key3", DbValue::None).into(),
                            ],
                        },
                    ],
                );
            }

            #[test]
            fn process_missing_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().keys().ids(1).query(),
                    "Id '1' not found",
                );
            }

            #[test]
            fn process_missing_alias_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().keys().ids("missing").query(),
                    "Alias 'missing' not found",
                );
            }

            #[test]
            fn process_zero_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().keys().ids(0).query(),
                    "Id '0' not found",
                );
            }
        }
    }
}
