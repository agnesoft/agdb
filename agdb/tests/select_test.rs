mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::QueryBuilder;
use test_db::TestDb;

mod select_values_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_alias_should_return_element() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("alias").query(), 1);
                db.exec_ids(QueryBuilder::select().ids("alias").query(), &[1]);
            }

            #[test]
            fn process_ids_should_return_elements_in_order() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias", "alias2"])
                        .query(),
                    2,
                );
                db.exec_ids(
                    QueryBuilder::select().ids(["alias", "alias2"]).query(),
                    &[1, 2],
                );
            }

            #[test]
            fn process_missing_alias_should_return_error() {
                let db = TestDb::new();
                db.exec_error(
                    QueryBuilder::select().ids("alias").query(),
                    "Alias 'alias' not found",
                );
            }

            #[test]
            fn process_missing_id_should_return_error() {
                let db = TestDb::new();
                db.exec_error(QueryBuilder::select().ids(1).query(), "Id '1' not found");
            }

            #[test]
            fn process_min_id_should_return_error() {
                let db = TestDb::new();
                db.exec_error(
                    QueryBuilder::select().ids(i64::MIN).query(),
                    "Id '-9223372036854775808' not found",
                );
            }

            #[test]
            fn process_zero_id_should_return_error() {
                let db = TestDb::new();
                db.exec_error(QueryBuilder::select().ids(0).query(), "Id '0' not found");
            }

            #[test]
            fn process_search_should_return_found_elements() {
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
                        .from(["alias1", "alias3"])
                        .to(["alias3", "alias5"])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::select()
                        .ids(QueryBuilder::search().from("alias1").query())
                        .query(),
                    &[1, -1, 3, -2, 5],
                );
            }

            #[test]
            fn process_embedded_search_should_return_found_elements() {
                let db = TestDb::new();

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["alias1", "alias2", "alias3", "alias4", "alias5"])
                        .values([
                            [("k", 1).into()],
                            [("k", 2).into()],
                            [("k", 3).into()],
                            [("k", 4).into()],
                            [("k", 5).into()],
                        ])
                        .query(),
                    5,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(["alias1", "alias3"])
                        .to(["alias3", "alias5"])
                        .query(),
                    2,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .search()
                        .from("alias1")
                        .where_()
                        .node()
                        .query(),
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId(-1),
                            to: DbId::default(),
                            values: vec![("k", 1).into()],
                        },
                        DbElement {
                            id: DbId(3),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("k", 3).into()],
                        },
                        DbElement {
                            id: DbId(5),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![("k", 5).into()],
                        },
                    ],
                );
            }
        }
    }
}
