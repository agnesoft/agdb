mod test_db;

use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::QueryBuilder;
use agdb::QueryCondition;
use agdb::SearchQuery;
use test_db::TestDb;

mod search_query {
    use super::*;

    mod query {
        use super::*;

        mod process {
            use super::*;

            #[test]
            fn process_indexes_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("username").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("username", "user1").into(), ("age", 20).into()],
                            vec![("username", "user2").into(), ("age", 20).into()],
                            vec![("username", "user3").into()],
                            vec![("username", "user4").into(), ("age", 33).into()],
                            vec![("username", "user5").into()],
                        ])
                        .query(),
                    5,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("username")
                        .value("user3")
                        .query(),
                    &[3],
                );
            }

            #[test]
            fn process_index_multiple_values_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("username", "user1").into(), ("age", 20).into()],
                            vec![("username", "user2").into(), ("age", 20).into()],
                            vec![("username", "user3").into()],
                            vec![("username", "user4").into(), ("age", 33).into()],
                            vec![("username", "user5").into()],
                        ])
                        .query(),
                    5,
                );

                db.exec_ids(
                    QueryBuilder::search().index("age").value(20).query(),
                    &[1, 2],
                );
            }

            #[test]
            fn process_index_missing_value_should_return_no_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("username", "user1").into(), ("age", 20).into()],
                            vec![("username", "user2").into(), ("age", 20).into()],
                            vec![("username", "user3").into()],
                            vec![("username", "user4").into(), ("age", 33).into()],
                            vec![("username", "user5").into()],
                        ])
                        .query(),
                    5,
                );

                db.exec_ids(QueryBuilder::search().index("age").value(50).query(), &[]);
            }

            #[test]
            fn process_missing_index_should_return_error() {
                let db = TestDb::new();

                db.exec_error(
                    QueryBuilder::search()
                        .index("missing")
                        .value("anything")
                        .query(),
                    "Index 'missing' not found",
                );
            }

            #[test]
            fn process_removed_index_should_return_error() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("username").query(), 0);
                db.exec_mut(QueryBuilder::remove().index("username").query(), 0);

                db.exec_error(
                    QueryBuilder::search()
                        .index("username")
                        .value("anything")
                        .query(),
                    "Index 'username' not found",
                );
            }

            #[test]
            fn process_index_without_condition_should_return_error() {
                let db = TestDb::new();
                let query = SearchQuery {
                    algorithm: agdb::SearchQueryAlgorithm::Index,
                    origin: agdb::QueryId::Id(DbId(0)),
                    destination: agdb::QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false,
                };

                db.exec_error(query, "Index condition is required for index search");
            }

            #[test]
            fn process_index_should_find_the_same_elements_as_the_scan_for_every_operand() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("n").query(), 0);
                let values: Vec<agdb::DbValue> = vec![
                    5.into(),
                    5_u64.into(),
                    5.0.into(),
                    (-5).into(),
                    (-5.0).into(),
                    0.into(),
                    0.0.into(),
                    (-0.0).into(),
                    5.5.into(),
                    u64::MAX.into(),
                    (1_i64 << 53).into(),
                    ((1_u64 << 53) + 1).into(),
                    vec![1_i64, 2].into(),
                    vec![1_u64, 2].into(),
                    vec![1.0, 2.0].into(),
                    vec![-1_i64].into(),
                    "5".into(),
                ];
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values(
                            values
                                .iter()
                                .map(|v| vec![("n", v.clone()).into()])
                                .collect::<Vec<_>>(),
                        )
                        .query(),
                    values.len() as u64,
                );

                for operand in &values {
                    let mut indexed = db
                        .exec_result(
                            QueryBuilder::search()
                                .index("n")
                                .value(operand.clone())
                                .query(),
                        )
                        .ids();
                    let mut scanned = db
                        .exec_result(
                            QueryBuilder::search()
                                .elements()
                                .where_()
                                .key("n")
                                .value(agdb::Comparison::Equal(operand.clone()))
                                .query(),
                        )
                        .ids();
                    indexed.sort();
                    scanned.sort();

                    assert!(!scanned.is_empty(), "{operand:?}");
                    assert_eq!(indexed, scanned, "{operand:?}");
                }
            }

            #[test]
            fn process_index_with_integer_operand_should_find_other_numeric_types() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("n").query(), 0);
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("n", 5).into()],
                            vec![("n", 5_u64).into()],
                            vec![("n", 5.0).into()],
                            vec![("n", -5).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search().index("n").value(5).query(),
                    &[1, 2, 3],
                );
                db.exec_ids(
                    QueryBuilder::search().index("n").value(5_u64).query(),
                    &[2, 1, 3],
                );
                db.exec_ids(
                    QueryBuilder::search().index("n").value(5.0).query(),
                    &[3, 1, 2],
                );
                db.exec_ids(QueryBuilder::search().index("n").value(-5).query(), &[4]);
                db.exec_ids(
                    QueryBuilder::search()
                        .index("n")
                        .value(-5_i64 as u64)
                        .query(),
                    &[],
                );
            }

            #[test]
            fn process_index_with_non_equal_comparison_should_return_error() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                let query = SearchQuery {
                    algorithm: agdb::SearchQueryAlgorithm::Index,
                    origin: agdb::QueryId::Id(DbId(0)),
                    destination: agdb::QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: agdb::QueryConditionLogic::And,
                        modifier: agdb::QueryConditionModifier::None,
                        data: agdb::QueryConditionData::KeyValue(agdb::KeyValueComparison {
                            key: "age".into(),
                            value: agdb::Comparison::GreaterThan(1.into()),
                        }),
                    }],
                    reverse: false,
                };

                db.exec_error(query, "Index condition must be an equality comparison");
            }

            #[test]
            fn process_index_with_non_key_value_condition_should_return_error() {
                let db = TestDb::new();
                let query = SearchQuery {
                    algorithm: agdb::SearchQueryAlgorithm::Index,
                    origin: agdb::QueryId::Id(DbId(0)),
                    destination: agdb::QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: agdb::QueryConditionLogic::And,
                        modifier: agdb::QueryConditionModifier::None,
                        data: agdb::QueryConditionData::Node,
                    }],
                    reverse: false,
                };

                db.exec_error(query, "Index condition must be key value");
            }

            #[test]
            fn process_index_where_key_value_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("username", "user1").into(), ("age", 20).into()],
                            vec![("username", "user2").into(), ("age", 20).into()],
                            vec![("username", "user3").into(), ("age", 20).into()],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("username")
                        .value("user2")
                        .query(),
                    &[2],
                );
            }

            #[test]
            fn process_index_where_multiple_conditions_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![
                                ("role", "admin").into(),
                                ("active", 1).into(),
                                ("name", "alice").into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("active", 0).into(),
                                ("name", "bob").into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("active", 1).into(),
                                ("name", "carol").into(),
                            ],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[1, 3],
                );
            }

            #[test]
            fn process_index_where_or_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("name", "alice").into()],
                            vec![("role", "admin").into(), ("name", "bob").into()],
                            vec![("role", "admin").into(), ("name", "carol").into()],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .where_()
                        .key("name")
                        .value("alice")
                        .or()
                        .key("name")
                        .value("carol")
                        .query(),
                    &[1, 3],
                );
            }

            #[test]
            fn process_index_where_not_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("username", "user1").into(), ("age", 20).into()],
                            vec![
                                ("username", "user2").into(),
                                ("age", 20).into(),
                                ("inactive", 1).into(),
                            ],
                            vec![("username", "user3").into(), ("age", 20).into()],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .not()
                        .keys("inactive")
                        .query(),
                    &[1, 3],
                );
            }

            #[test]
            fn process_index_where_node_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("tag").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([vec![("tag", "x").into()], vec![("tag", "x").into()]])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("tag")
                        .value("x")
                        .where_()
                        .node()
                        .query(),
                    &[1, 2],
                );
            }

            #[test]
            fn process_index_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .limit(2)
                        .query(),
                    &[1, 2],
                );
            }

            #[test]
            fn process_index_offset_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(2)
                        .query(),
                    &[3, 4],
                );
            }

            #[test]
            fn process_index_offset_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                            vec![("age", 20).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(1)
                        .limit(2)
                        .query(),
                    &[2, 3],
                );
            }

            #[test]
            fn process_index_order_by_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("name", "carol").into()],
                            vec![("role", "admin").into(), ("name", "alice").into()],
                            vec![("role", "admin").into(), ("name", "bob").into()],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .query(),
                    &[2, 3, 1],
                );
            }

            #[test]
            fn process_index_order_by_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("name", "carol").into()],
                            vec![("role", "admin").into(), ("name", "alice").into()],
                            vec![("role", "admin").into(), ("name", "bob").into()],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .limit(2)
                        .query(),
                    &[2, 3],
                );
            }

            #[test]
            fn process_index_where_and_limit_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 0).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[1, 3, 4],
                );
            }

            #[test]
            fn process_index_where_nested_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![
                                ("role", "admin").into(),
                                ("active", 1).into(),
                                ("level", 1).into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("active", 1).into(),
                                ("level", 2).into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("active", 0).into(),
                                ("level", 3).into(),
                            ],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .where_()
                        .key("active")
                        .value(1)
                        .and()
                        .where_()
                        .key("level")
                        .value(1)
                        .or()
                        .key("level")
                        .value(2)
                        .end_where()
                        .query(),
                    &[1, 2],
                );
            }

            #[test]
            fn process_index_offset_where_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 0).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .offset(1)
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[3, 4],
                );
            }

            #[test]
            fn process_index_limit_where_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 0).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .limit(2)
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[1, 3],
                );
            }

            #[test]
            fn process_index_offset_limit_where_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 0).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                            vec![("role", "admin").into(), ("active", 1).into()],
                        ])
                        .query(),
                    4,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .offset(1)
                        .limit(1)
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[3],
                );
            }

            #[test]
            fn process_index_order_by_where_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("role").query(), 0);

                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([
                            vec![
                                ("role", "admin").into(),
                                ("name", "carol").into(),
                                ("active", 1).into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("name", "alice").into(),
                                ("active", 0).into(),
                            ],
                            vec![
                                ("role", "admin").into(),
                                ("name", "bob").into(),
                                ("active", 1).into(),
                            ],
                        ])
                        .query(),
                    3,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("role")
                        .value("admin")
                        .order_by([DbKeyOrder::Asc("name".into())])
                        .where_()
                        .key("active")
                        .value(1)
                        .query(),
                    &[3, 1],
                );
            }

            #[test]
            fn process_index_offset_limit_beyond_results_should_return_matching_elements() {
                let db = TestDb::new();
                db.exec_mut(QueryBuilder::insert().index("age").query(), 0);
                db.exec_mut(
                    QueryBuilder::insert()
                        .nodes()
                        .values([vec![("age", 20).into()], vec![("age", 20).into()]])
                        .query(),
                    2,
                );

                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(1)
                        .limit(10)
                        .query(),
                    &[2],
                );
                db.exec_ids(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(5)
                        .query(),
                    &[],
                );
            }
        }
    }
}
