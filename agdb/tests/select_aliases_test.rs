mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::QueryBuilder;
use test_db::TestDb;

mod select_aliases_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_missing_id_should_return_error() {
                let db = TestDb::new();
                db.exec_error(
                    QueryBuilder::select().aliases().ids(1).query(),
                    "Id '1' not found",
                );
            }

            #[test]
            fn process_missing_alias_should_return_error() {
                let db = TestDb::new();
                db.exec_error(
                    QueryBuilder::select().aliases().ids("alias").query(),
                    "Alias 'alias' not found",
                );
            }

            #[test]
            fn process_ids_should_return_aliases() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2"])
                        .query(),
                    2,
                );
                db.exec_elements(
                    QueryBuilder::select().aliases().ids([1, 2]).query(),
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias1").into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias2").into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_aliases_should_return_aliases() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2"])
                        .query(),
                    2,
                );
                db.exec_elements(
                    QueryBuilder::select()
                        .aliases()
                        .ids(["alias1", "alias2"])
                        .query(),
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias1").into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias2").into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_should_return_aliases_of_found_elements() {
                let db = TestDb::new();

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2", "alias3", "alias4", "alias5"])
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .values_uniform([
                            ("key1", 1).into(),
                            ("key2", 10).into(),
                            ("key3", 100).into(),
                        ])
                        .query(),
                    2,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .aliases()
                        .ids(QueryBuilder::search().from(3).query())
                        .query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("alias", "alias3").into()],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("alias", "alias5").into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_alt_should_return_aliases_of_found_elements() {
                let db = TestDb::new();

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2", "alias3", "alias4", "alias5"])
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3])
                        .to([3, 5])
                        .values_uniform([
                            ("key1", 1).into(),
                            ("key2", 10).into(),
                            ("key3", 100).into(),
                        ])
                        .query(),
                    2,
                );

                db.exec_elements(
                    QueryBuilder::select().aliases().search().from(3).query(),
                    &[
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("alias", "alias3").into()],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("alias", "alias5").into()],
                        },
                    ],
                );
            }
        }
    }
}

mod select_all_aliases_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_empty_db_should_return_no_aliases() {
                let db = TestDb::new();
                db.exec(QueryBuilder::select().aliases().query(), 0);
            }

            #[test]
            fn process_should_return_all_aliases() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2", "alias3"])
                        .query(),
                    3,
                );
                db.exec_elements(
                    QueryBuilder::select().aliases().query(),
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias1").into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias2").into()],
                        },
                        DbElement {
                            id: DbId(3),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: vec![("alias", "alias3").into()],
                        },
                    ],
                );
            }
        }
    }
}
