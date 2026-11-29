mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::QueryBuilder;
use agdb::SelectEdgeCountQuery;
use test_db::TestDb;

mod select_edge_count_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_ids_should_return_edge_counts() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert().edges().from("from").to("to").query(),
                    1,
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count().ids("from").query(),
                    1,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId(-1),
                        to: DbId::default(),
                        values: vec![("edge_count", 1_u64).into()],
                    }],
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count().ids("to").query(),
                    1,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId::default(),
                        to: DbId(-1),
                        values: vec![("edge_count", 1_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_from_ids_should_return_outgoing_edge_counts() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert().edges().from("from").to("to").query(),
                    1,
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count_from().ids("from").query(),
                    1,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId(-1),
                        to: DbId::default(),
                        values: vec![("edge_count", 1_u64).into()],
                    }],
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count_from().ids("to").query(),
                    0,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId::default(),
                        to: DbId(-1),
                        values: vec![("edge_count", 0_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_to_ids_should_return_incoming_edge_counts() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert().edges().from("from").to("to").query(),
                    1,
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count_to().ids("from").query(),
                    0,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId(-1),
                        to: DbId::default(),
                        values: vec![("edge_count", 0_u64).into()],
                    }],
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count_to().ids("to").query(),
                    1,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId::default(),
                        to: DbId(-1),
                        values: vec![("edge_count", 1_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_multiple_edges_should_return_edge_counts() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["node1", "node2", "node3"])
                        .query(),
                    3,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(["node1", "node2", "node1"])
                        .to(["node2", "node3", "node3"])
                        .query(),
                    3,
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .edge_count()
                        .ids(["node1", "node2", "node3"])
                        .query(),
                    6,
                    &[
                        DbElement {
                            id: DbId(1),
                            from: DbId(-3),
                            to: DbId::default(),
                            values: vec![("edge_count", 2_u64).into()],
                        },
                        DbElement {
                            id: DbId(2),
                            from: DbId(-2),
                            to: DbId(-1),
                            values: vec![("edge_count", 2_u64).into()],
                        },
                        DbElement {
                            id: DbId(3),
                            from: DbId::default(),
                            to: DbId(-3),
                            values: vec![("edge_count", 2_u64).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_search_should_return_edge_counts_of_found_elements() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["node1", "node2", "node3"])
                        .query(),
                    3,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(["node1", "node3", "node2", "node2"])
                        .to(["node3", "node2", "node1", "node2"])
                        .query(),
                    4,
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .edge_count()
                        .ids(
                            QueryBuilder::search()
                                .from("node1")
                                .where_()
                                .edge_count(4)
                                .query(),
                        )
                        .query(),
                    4,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId(-4),
                        to: DbId(-4),
                        values: vec![("edge_count", 4_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_search_alt_should_return_edge_counts_of_found_elements() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["node1", "node2", "node3"])
                        .query(),
                    3,
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(["node1", "node3", "node2", "node2"])
                        .to(["node3", "node2", "node1", "node2"])
                        .query(),
                    4,
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .edge_count()
                        .search()
                        .from("node1")
                        .where_()
                        .edge_count(4)
                        .query(),
                    4,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId(-4),
                        to: DbId(-4),
                        values: vec![("edge_count", 4_u64).into()],
                    }],
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .edge_count_from()
                        .search()
                        .from("node1")
                        .where_()
                        .edge_count(4)
                        .query(),
                    2,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId(-4),
                        to: DbId(-4),
                        values: vec![("edge_count", 2_u64).into()],
                    }],
                );

                db.exec_count_elements(
                    QueryBuilder::select()
                        .edge_count_to()
                        .search()
                        .from("node1")
                        .where_()
                        .edge_count(4)
                        .query(),
                    2,
                    &[DbElement {
                        id: DbId(2),
                        from: DbId(-4),
                        to: DbId(-4),
                        values: vec![("edge_count", 2_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_edge_id_should_return_zero_count() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert().edges().from("from").to("to").query(),
                    1,
                );

                db.exec_count_elements(
                    QueryBuilder::select().edge_count().ids(-1).query(),
                    0,
                    &[DbElement {
                        id: DbId(-1),
                        from: DbId(1),
                        to: DbId(2),
                        values: vec![("edge_count", 0_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_neither_from_nor_to_should_return_zero_count() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["from", "to"])
                        .query(),
                    2,
                );
                db.exec_mut(
                    QueryBuilder::insert().edges().from("from").to("to").query(),
                    1,
                );

                db.exec_count_elements(
                    SelectEdgeCountQuery {
                        ids: "from".into(),
                        from: false,
                        to: false,
                    },
                    0,
                    &[DbElement {
                        id: DbId(1),
                        from: DbId(-1),
                        to: DbId::default(),
                        values: vec![("edge_count", 0_u64).into()],
                    }],
                );
            }

            #[test]
            fn process_missing_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().edge_count().ids(1).query(),
                    "Id '1' not found",
                );
            }

            #[test]
            fn process_missing_alias_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().edge_count().ids("missing").query(),
                    "Alias 'missing' not found",
                );
            }

            #[test]
            fn process_zero_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::select().edge_count().ids(0).query(),
                    "Id '0' not found",
                );
            }
        }
    }
}

mod select_all_edge_count_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_empty_db_should_return_zero_count() {
                let db = TestDb::new();

                let result = db.exec_result(QueryBuilder::select().edge_count().query());
                assert_eq!(result.result, 0);
                assert!(result.elements.is_empty());
            }

            #[test]
            fn process_should_return_edge_count() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 1, 2])
                        .to([2, 1, 3])
                        .query(),
                    3,
                );

                let result = db.exec_result(QueryBuilder::select().edge_count().query());
                assert_eq!(result.result, 3);
                assert!(result.elements.is_empty());
            }

            #[test]
            fn process_after_removal_should_return_remaining_edge_count() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 1, 2, 3])
                        .to([2, 2, 3, 1])
                        .query(),
                    4,
                );
                db.exec_mut(QueryBuilder::remove().ids([-1, 3]).query(), 2);

                let result = db.exec_result(QueryBuilder::select().edge_count().query());
                assert_eq!(result.result, 1);

                db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                let result = db.exec_result(QueryBuilder::select().edge_count().query());
                assert_eq!(result.result, 2);
            }
        }
    }
}
