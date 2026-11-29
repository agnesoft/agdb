mod test_db;

use agdb::DbElement;
use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::QueryBuilder;
use test_db::TestDb;

mod search_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_from_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).query(),
                    &[1, -1, 3, -2, 5, -3, 7, -4, 9],
                );
            }

            #[test]
            fn process_from_multiple_edges_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).query(),
                    &[1, -5, -1, 2, -6, -2, 3, -7, -3, 4, -8, -4, 5],
                );
            }

            #[test]
            fn process_from_circular_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3])
                        .to([2, 3, 1])
                        .query(),
                    3,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).query(),
                    &[1, -1, 2, -2, 3, -3],
                );
            }

            #[test]
            fn process_from_self_referential_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 1])
                        .to([1, 1])
                        .query(),
                    2,
                );
                db.exec_ids(QueryBuilder::search().from(1).query(), &[1, -2, -1]);
            }

            #[test]
            fn process_from_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).limit(5).query(),
                    &[1, -1, 3, -2, 5],
                );
            }

            #[test]
            fn process_from_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).offset(4).query(),
                    &[5, -3, 7, -4, 9],
                );
            }

            #[test]
            fn process_from_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).offset(4).limit(2).query(),
                    &[5, -3],
                );
            }

            #[test]
            fn process_from_to_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).to(4).query(),
                    &[1, -1, 2, -2, 3, -3, 4],
                );
            }

            #[test]
            fn process_from_to_shortcut_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1])
                        .to([2, 3, 4, 5, 5])
                        .query(),
                    5,
                );
                db.exec_ids(QueryBuilder::search().from(1).to(5).query(), &[1, -5, 5]);
            }

            #[test]
            fn process_from_to_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).to(4).limit(4).query(),
                    &[1, -1, 2, -2],
                );
            }

            #[test]
            fn process_from_to_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).to(4).offset(3).query(),
                    &[-2, 3, -3, 4],
                );
            }

            #[test]
            fn process_from_to_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from(1)
                        .to(4)
                        .offset(3)
                        .limit(2)
                        .query(),
                    &[-2, 3],
                );
            }

            #[test]
            fn process_to_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().to(9).query(),
                    &[9, -4, 7, -3, 5, -2, 3, -1, 1],
                );
            }

            #[test]
            fn process_to_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(QueryBuilder::search().to(9).limit(3).query(), &[9, -4, 7]);
            }

            #[test]
            fn process_to_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().to(9).offset(2).query(),
                    &[7, -3, 5, -2, 3, -1, 1],
                );
            }

            #[test]
            fn process_to_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7])
                        .to([3, 5, 7, 9])
                        .query(),
                    4,
                );
                db.exec_ids(
                    QueryBuilder::search().to(9).offset(2).limit(4).query(),
                    &[7, -3, 5, -2],
                );
            }

            #[test]
            fn process_from_ordered_by_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("users").query(), 1);

                let users = db.exec_mut_result(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            [("name", "z").into(), ("age", 31).into(), ("id", 1).into()],
                            [("name", "x").into(), ("age", 12).into(), ("id", 2).into()],
                            [("name", "y").into(), ("age", 57).into(), ("id", 3).into()],
                            [("name", "a").into(), ("age", 60).into(), ("id", 4).into()],
                            [("name", "f").into(), ("age", 4).into(), ("id", 5).into()],
                            [("name", "s").into(), ("age", 18).into(), ("id", 6).into()],
                            [("name", "y").into(), ("age", 28).into(), ("id", 7).into()],
                            [("name", "k").into(), ("age", 9).into(), ("id", 8).into()],
                            [("name", "w").into(), ("age", 6).into(), ("id", 9).into()],
                            [("name", "c").into(), ("age", 5).into(), ("id", 10).into()],
                        ])
                        .query(),
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from("users")
                        .to(users)
                        .query(),
                    10,
                );

                db.exec_ids(
                    QueryBuilder::select()
                        .ids(
                            QueryBuilder::search()
                                .from("users")
                                .order_by([
                                    DbKeyOrder::Desc("age".into()),
                                    DbKeyOrder::Asc("name".into()),
                                ])
                                .query(),
                        )
                        .query(),
                    &[
                        5, 4, 2, 8, 7, 3, 9, 10, 11, 6, 1, -10, -9, -8, -7, -6, -5, -4, -3, -2, -1,
                    ],
                );
            }

            #[test]
            fn process_from_ordered_by_limit_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("users").query(), 1);

                let users = db.exec_mut_result(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            [("name", "z").into(), ("age", 31).into(), ("id", 1).into()],
                            [("name", "x").into(), ("age", 12).into(), ("id", 2).into()],
                            [("name", "y").into(), ("age", 57).into(), ("id", 3).into()],
                            [("name", "a").into(), ("age", 60).into(), ("id", 4).into()],
                            [("name", "f").into(), ("age", 4).into(), ("id", 5).into()],
                            [("name", "s").into(), ("age", 18).into(), ("id", 6).into()],
                            [("name", "y").into(), ("age", 28).into(), ("id", 7).into()],
                            [("name", "k").into(), ("age", 9).into(), ("id", 8).into()],
                            [("name", "w").into(), ("age", 6).into(), ("id", 9).into()],
                            [("name", "c").into(), ("age", 5).into(), ("id", 10).into()],
                        ])
                        .query(),
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from("users")
                        .to(users)
                        .query(),
                    10,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .ids(
                            QueryBuilder::search()
                                .from("users")
                                .order_by([
                                    DbKeyOrder::Desc("age".into()),
                                    DbKeyOrder::Asc("name".into()),
                                ])
                                .offset(3)
                                .limit(3)
                                .query(),
                        )
                        .query(),
                    &[
                        DbElement {
                            id: DbId(8),
                            from: DbId::default(),
                            to: DbId(-7),
                            values: vec![
                                ("name", "y").into(),
                                ("age", 28).into(),
                                ("id", 7).into(),
                            ],
                        },
                        DbElement {
                            id: DbId(7),
                            from: DbId::default(),
                            to: DbId(-6),
                            values: vec![
                                ("name", "s").into(),
                                ("age", 18).into(),
                                ("id", 6).into(),
                            ],
                        },
                        DbElement {
                            id: DbId(3),
                            from: DbId::default(),
                            to: DbId(-2),
                            values: vec![
                                ("name", "x").into(),
                                ("age", 12).into(),
                                ("id", 2).into(),
                            ],
                        },
                    ],
                );
            }

            #[test]
            fn process_to_ordered_by_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().aliases("users").query(), 1);

                let users = db.exec_mut_result(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("name", "z").into(), ("age", 31).into(), ("id", 1).into()],
                            vec![("name", "x").into(), ("id", 2).into()],
                            vec![("name", "y").into(), ("age", 57).into(), ("id", 3).into()],
                            vec![("name", "a").into(), ("age", 60).into(), ("id", 4).into()],
                            vec![("name", "f").into(), ("age", 4).into(), ("id", 5).into()],
                            vec![("name", "s").into(), ("age", 18).into(), ("id", 6).into()],
                            vec![("name", "y").into(), ("age", 28).into(), ("id", 7).into()],
                            vec![("name", "k").into(), ("id", 8).into()],
                            vec![("name", "w").into(), ("age", 6).into(), ("id", 9).into()],
                            vec![("name", "c").into(), ("age", 5).into(), ("id", 10).into()],
                        ])
                        .query(),
                );
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from(users)
                        .to("users")
                        .query(),
                    10,
                );

                db.exec_elements(
                    QueryBuilder::select()
                        .ids(
                            QueryBuilder::search()
                                .to("users")
                                .order_by([
                                    DbKeyOrder::Asc("age".into()),
                                    DbKeyOrder::Desc("name".into()),
                                ])
                                .limit(3)
                                .query(),
                        )
                        .query(),
                    &[
                        DbElement {
                            id: DbId(6),
                            from: DbId(-5),
                            to: DbId::default(),
                            values: vec![("name", "f").into(), ("age", 4).into(), ("id", 5).into()],
                        },
                        DbElement {
                            id: DbId(11),
                            from: DbId(-10),
                            to: DbId::default(),
                            values: vec![
                                ("name", "c").into(),
                                ("age", 5).into(),
                                ("id", 10).into(),
                            ],
                        },
                        DbElement {
                            id: DbId(10),
                            from: DbId(-9),
                            to: DbId::default(),
                            values: vec![("name", "w").into(), ("age", 6).into(), ("id", 9).into()],
                        },
                    ],
                );
            }

            #[test]
            fn process_breadth_first_from_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().breadth_first().from(1).query(),
                    &[1, -5, -1, 3, -6, -2, 5, -7, -3, 7, -8, -4, 9],
                );
            }

            #[test]
            fn process_depth_first_from_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .depth_first()
                        .from(1)
                        .limit(3)
                        .query(),
                    &[1, -5, 3],
                );
            }

            #[test]
            fn process_depth_first_from_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .depth_first()
                        .from(1)
                        .offset(3)
                        .query(),
                    &[-6, 5, -7, 7, -8, 9, -4, -3, -2, -1],
                );
            }

            #[test]
            fn process_depth_first_from_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .depth_first()
                        .from(1)
                        .offset(3)
                        .limit(3)
                        .query(),
                    &[-6, 5, -7],
                );
            }

            #[test]
            fn process_depth_first_from_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().depth_first().from(1).query(),
                    &[1, -5, 3, -6, 5, -7, 7, -8, 9, -4, -3, -2, -1],
                );
            }

            #[test]
            fn process_depth_first_to_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().depth_first().to(9).query(),
                    &[9, -8, 7, -7, 5, -6, 3, -5, 1, -1, -2, -3, -4],
                );
            }

            #[test]
            fn process_depth_first_to_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().depth_first().to(9).limit(3).query(),
                    &[9, -8, 7],
                );
            }

            #[test]
            fn process_depth_first_to_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().depth_first().to(9).offset(3).query(),
                    &[-7, 5, -6, 3, -5, 1, -1, -2, -3, -4],
                );
            }

            #[test]
            fn process_depth_first_to_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(10).query(), 10);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 3, 5, 7, 1, 3, 5, 7])
                        .to([3, 5, 7, 9, 3, 5, 7, 9])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .depth_first()
                        .to(9)
                        .offset(3)
                        .limit(3)
                        .query(),
                    &[-7, 5, -6],
                );
            }

            #[test]
            fn process_to_from_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(4).query(), 4);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3])
                        .to([2, 3, 4])
                        .query(),
                    3,
                );
                db.exec_ids(
                    QueryBuilder::search().to(4).from(1).query(),
                    &[1, -1, 2, -2, 3, -3, 4],
                );
            }

            #[test]
            fn process_to_from_same_as_forward_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1, 2, 3, 4])
                        .to([2, 3, 4, 5, 2, 3, 4, 5])
                        .query(),
                    8,
                );
                db.exec_ids(
                    QueryBuilder::search().from(1).to(4).query(),
                    &[1, -1, 2, -2, 3, -3, 4],
                );
                db.exec_ids(
                    QueryBuilder::search().to(4).from(1).query(),
                    &[1, -1, 2, -2, 3, -3, 4],
                );
            }

            #[test]
            fn process_to_from_no_path_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);
                db.exec_ids(QueryBuilder::search().to(3).from(1).query(), &[]);
            }

            #[test]
            fn process_to_from_same_origin_destination_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(1).query(), 1);
                db.exec_ids(QueryBuilder::search().to(1).from(1).query(), &[]);
            }

            #[test]
            fn process_to_from_shortcut_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2, 3, 4, 1])
                        .to([2, 3, 4, 5, 5])
                        .query(),
                    5,
                );
                db.exec_ids(QueryBuilder::search().to(5).from(1).query(), &[1, -5, 5]);
            }

            #[test]
            fn process_to_from_with_conditions_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );
                db.exec_ids(
                    QueryBuilder::search().to(3).from(1).where_().node().query(),
                    &[1, 2, 3],
                );
            }

            #[test]
            fn process_from_to_offset_beyond_results_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );
                db.exec_ids(QueryBuilder::search().from(1).to(3).offset(10).query(), &[]);
                db.exec_ids(
                    QueryBuilder::search()
                        .from(1)
                        .to(3)
                        .offset(4)
                        .limit(2)
                        .query(),
                    &[3],
                );
            }

            #[test]
            fn process_from_to_offset_limit_overflow_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from(1)
                        .to(3)
                        .offset(1)
                        .limit(u64::MAX)
                        .query(),
                    &[-1, 2, -2, 3],
                );
            }

            #[test]
            fn process_from_offset_limit_overflow_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .from(1)
                        .offset(1)
                        .limit(u64::MAX)
                        .query(),
                    &[-1, 2, -2, 3],
                );
            }

            #[test]
            fn process_from_missing_id_should_return_error() {
                let db = TestDb::new();

                db.exec_error(QueryBuilder::search().from(1).query(), "Id '1' not found");
            }

            #[test]
            fn process_from_missing_alias_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::search().from("missing").query(),
                    "Alias 'missing' not found",
                );
            }

            #[test]
            fn process_to_missing_alias_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::search().to("missing").query(),
                    "Alias 'missing' not found",
                );
            }

            #[test]
            fn process_from_to_missing_destination_should_return_error() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(2).query(), 2);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                db.exec_error(
                    QueryBuilder::search().from(1).to(42).query(),
                    "Id '42' not found",
                );
            }

            #[test]
            fn process_empty_db_elements_should_return_no_elements() {
                let db = TestDb::new();

                db.exec_ids(QueryBuilder::search().elements().query(), &[]);
            }

            #[test]
            fn process_from_isolated_node_should_return_only_origin() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                for query in [
                    QueryBuilder::search().from(2).query(),
                    QueryBuilder::search().breadth_first().from(2).query(),
                    QueryBuilder::search().depth_first().from(2).query(),
                ] {
                    db.exec_ids(query, &[2]);
                }
            }

            #[test]
            fn process_from_edge_should_continue_to_edge_target() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );

                db.exec_ids(QueryBuilder::search().from(-1).query(), &[-1, 2, -2, 3]);
            }

            #[test]
            fn process_algorithms_should_visit_same_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(7).query(), 7);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 1, 2, 2, 3, 3, 7])
                        .to([2, 3, 4, 5, 6, 7, 1])
                        .query(),
                    7,
                );

                let mut breadth = db
                    .exec_result(QueryBuilder::search().breadth_first().from(1).query())
                    .ids();
                let mut depth = db
                    .exec_result(QueryBuilder::search().depth_first().from(1).query())
                    .ids();
                breadth.sort_by_key(|id| id.0);
                depth.sort_by_key(|id| id.0);

                assert_eq!(breadth, depth);
                assert_eq!(breadth.len(), 14);
            }

            #[test]
            fn process_breadth_first_should_order_by_distance() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(5).query(), 5);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 1, 2, 3])
                        .to([2, 3, 4, 5])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search().breadth_first().from(1).query(),
                    &[1, -2, -1, 3, 2, -4, -3, 5, 4],
                );
            }

            #[test]
            fn process_limit_larger_than_results_should_return_all() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search().from(1).limit(1000).query(),
                    &[1, -1, 2, -2, 3],
                );
            }

            #[test]
            fn process_limit_u64_max_should_return_all() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                db.exec_ids(
                    QueryBuilder::search().elements().limit(u64::MAX).query(),
                    &[1, 2, 3],
                );
            }

            #[test]
            fn process_offset_u64_max_should_return_nothing() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                db.exec_ids(
                    QueryBuilder::search().elements().offset(u64::MAX).query(),
                    &[],
                );
            }

            #[test]
            fn process_offset_equal_to_results_should_return_nothing() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);

                db.exec_ids(QueryBuilder::search().elements().offset(3).query(), &[]);
            }

            #[test]
            fn process_order_by_equal_keys_should_use_next_key() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            [("a", 1).into(), ("b", 3).into()],
                            [("a", 1).into(), ("b", 1).into()],
                            [("a", 0).into(), ("b", 9).into()],
                            [("a", 1).into(), ("b", 2).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .elements()
                        .order_by([DbKeyOrder::Asc("a".into()), DbKeyOrder::Desc("b".into())])
                        .query(),
                    &[3, 1, 4, 2],
                );
            }

            #[test]
            fn process_order_by_with_limit_and_offset_should_page_sorted_results() {
                let db = TestDb::new();
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            [("n", 5).into()],
                            [("n", 3).into()],
                            [("n", 4).into()],
                            [("n", 1).into()],
                            [("n", 2).into()],
                        ])
                        .query(),
                    5,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .elements()
                        .order_by(DbKeyOrder::Asc("n".into()))
                        .offset(1)
                        .limit(3)
                        .query(),
                    &[5, 2, 3],
                );
            }

            #[test]
            fn process_to_from_unreachable_should_return_empty_for_every_origin() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().nodes().count(3).query(), 3);
                db.exec_mut(QueryBuilder::insert().edges().from(1).to(2).query(), 1);

                db.exec_ids(QueryBuilder::search().from(3).to(1).query(), &[]);
                db.exec_ids(QueryBuilder::search().to(3).from(1).query(), &[]);
            }
        }
    }
}
