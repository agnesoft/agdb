#![cfg(feature = "serde")]

use agdb::Comparison;
use agdb::CountComparison;
use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::InsertAliasesQuery;
use agdb::InsertNodesQuery;
use agdb::QueryBuilder;
use agdb::QueryCondition;
use agdb::QueryConditionData;
use agdb::QueryConditionLogic;
use agdb::QueryConditionModifier;
use agdb::QueryId;
use agdb::QueryIds;
use agdb::QueryType;
use agdb::QueryValues;
use agdb::RemoveQuery;
use agdb::SearchQuery;
use agdb::SearchQueryAlgorithm;
use agdb::SelectValuesQuery;

fn search_from(origin: i64) -> SearchQuery {
    SearchQuery {
        algorithm: SearchQueryAlgorithm::BreadthFirst,
        origin: QueryId::Id(DbId(origin)),
        destination: QueryId::Id(DbId(0)),
        limit: 0,
        offset: 0,
        order_by: vec![],
        conditions: vec![],
        reverse: false,
    }
}

fn ids(values: &[i64]) -> QueryIds {
    QueryIds::Ids(values.iter().map(|v| QueryId::Id(DbId(*v))).collect())
}

macro_rules! check_ids_kinds {
    ($build:expr) => {{
        let one = QueryIds::One(QueryId::Id(DbId(1)));
        let two = ids(&[1, 2]);
        let alias = QueryIds::One(QueryId::Alias("a".to_string()));
        let aliases = QueryIds::Ids(vec![
            QueryId::Alias("a".to_string()),
            QueryId::Alias("b".to_string()),
        ]);
        let search = QueryIds::Search(search_from(1));
        let build = $build;

        assert_eq!(build(1_i64.into()), one, "i64");
        assert_eq!(build(DbId(1).into()), one, "DbId");
        assert_eq!(build(QueryId::Id(DbId(1)).into()), one, "QueryId");
        assert_eq!(build("a".into()), alias, "&str");
        assert_eq!(build("a".to_string().into()), alias, "String");
        assert_eq!(build((&"a".to_string()).into()), alias, "&String");
        assert_eq!(build(vec![1_i64, 2].into()), two, "Vec<i64>");
        assert_eq!(build((&vec![1_i64, 2]).into()), two, "&Vec<i64>");
        assert_eq!(build((&[1_i64, 2][..]).into()), two, "&[i64]");
        assert_eq!(build([1_i64, 2].into()), two, "[i64; 2]");
        assert_eq!(build(vec!["a", "b"].into()), aliases, "Vec<&str>");
        assert_eq!(build(search_from(1).into()), search, "SearchQuery");
        assert_eq!(build(Vec::<i64>::new().into()), ids(&[]), "empty Vec");
        assert_eq!(
            build(vec![i64::MIN, i64::MAX, 0, -1].into()),
            ids(&[i64::MIN, i64::MAX, 0, -1]),
            "i64 extremes"
        );
    }};
}

mod query_builder {
    use super::*;

    #[test]
    fn query_builder_should_build_queries_that_survive_a_serde_round_trip() {
        let queries: Vec<QueryType> = vec![
            QueryBuilder::insert()
                .aliases(["a", "b"])
                .ids([1, 2])
                .query()
                .into(),
            QueryBuilder::insert().edges().from(1).to(2).query().into(),
            QueryBuilder::insert().index("k").query().into(),
            QueryBuilder::insert().nodes().count(2).query().into(),
            QueryBuilder::insert()
                .values_uniform([("k", 1).into()])
                .ids(1)
                .query()
                .into(),
            QueryBuilder::remove().ids([1, 2]).query().into(),
            QueryBuilder::remove().aliases(["a"]).query().into(),
            QueryBuilder::remove().index("k").query().into(),
            QueryBuilder::remove().values(["k"]).ids(1).query().into(),
            QueryBuilder::search()
                .depth_first()
                .from("a")
                .offset(1)
                .limit(u64::MAX)
                .where_()
                .key("k")
                .value(Comparison::Equal(i64::MIN.into()))
                .query()
                .into(),
            QueryBuilder::select().aliases().ids(1).query().into(),
            QueryBuilder::select().aliases().query().into(),
            QueryBuilder::select().edge_count().ids(1).query().into(),
            QueryBuilder::select().edge_count().query().into(),
            QueryBuilder::select().indexes().query().into(),
            QueryBuilder::select().keys().ids(1).query().into(),
            QueryBuilder::select().key_count().ids(1).query().into(),
            QueryBuilder::select().node_count().query().into(),
            QueryBuilder::select().values(["k"]).ids(1).query().into(),
        ];

        for query in queries {
            let json = serde_json::to_string(&query).unwrap();
            let back: QueryType = serde_json::from_str(&json).unwrap();

            assert_eq!(back, query, "json: {json}");
        }
    }

    #[test]
    fn query_builder_should_build_a_search_equal_to_the_struct_built_query() {
        let built = QueryBuilder::search()
            .breadth_first()
            .from(1)
            .to(5)
            .order_by([DbKeyOrder::Desc("k".into()), DbKeyOrder::Asc("l".into())])
            .offset(2)
            .limit(3)
            .where_()
            .node()
            .or()
            .not()
            .distance(CountComparison::LessThan(4))
            .and()
            .key("k")
            .value(Comparison::GreaterThanOrEqual(1.into()))
            .query();

        assert_eq!(
            built,
            SearchQuery {
                algorithm: SearchQueryAlgorithm::BreadthFirst,
                origin: QueryId::Id(DbId(1)),
                destination: QueryId::Id(DbId(5)),
                limit: 3,
                offset: 2,
                order_by: vec![DbKeyOrder::Desc("k".into()), DbKeyOrder::Asc("l".into())],
                conditions: vec![
                    QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node,
                    },
                    QueryCondition {
                        logic: QueryConditionLogic::Or,
                        modifier: QueryConditionModifier::Not,
                        data: QueryConditionData::Distance(CountComparison::LessThan(4)),
                    },
                    QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(agdb::KeyValueComparison {
                            key: "k".into(),
                            value: Comparison::GreaterThanOrEqual(1.into()),
                        }),
                    },
                ],
                reverse: false,
            }
        );
    }

    #[test]
    fn query_builder_should_build_the_same_query_every_time() {
        let build = || {
            QueryBuilder::select()
                .values(["a", "b"])
                .search()
                .from("root")
                .limit(10)
                .query()
        };

        assert_eq!(build(), build());
    }

    mod insert {
        use super::*;

        #[test]
        fn insert_should_start_a_builder_whose_queries_are_independent() {
            let first = QueryBuilder::insert().nodes().count(1).query();
            let second = QueryBuilder::insert().nodes().count(2).query();

            assert_ne!(first, second);
            assert_eq!(first.count, 1);
            assert_eq!(second.count, 2);
        }
    }

    mod remove {
        use super::*;

        #[test]
        fn remove_should_start_a_builder_producing_a_remove_query() {
            assert_eq!(
                QueryBuilder::remove().ids(1).query(),
                RemoveQuery(QueryIds::One(QueryId::Id(DbId(1))))
            );
        }
    }

    mod search {
        use super::*;

        #[test]
        fn search_should_start_a_search_with_the_default_algorithm_and_no_conditions() {
            assert_eq!(QueryBuilder::search().from(7).query(), search_from(7));
        }
    }

    mod select {
        use super::*;

        #[test]
        fn select_should_start_a_builder_producing_a_select_values_query() {
            assert_eq!(
                QueryBuilder::select().values(["k"]).ids(1).query(),
                SelectValuesQuery {
                    keys: vec!["k".into()],
                    ids: QueryIds::One(QueryId::Id(DbId(1))),
                }
            );
        }
    }
}

mod insert {
    use super::*;

    mod aliases {
        use super::*;

        #[test]
        fn aliases_should_accept_every_alias_source() {
            let expected = vec!["a".to_string()];
            let expected2 = vec!["a".to_string(), "b".to_string()];
            let build = |q: InsertAliasesQuery| q.aliases;

            assert_eq!(
                build(QueryBuilder::insert().aliases("a").ids(1).query()),
                expected,
                "&str"
            );
            assert_eq!(
                build(
                    QueryBuilder::insert()
                        .aliases("a".to_string())
                        .ids(1)
                        .query()
                ),
                expected,
                "String"
            );
            let owned = "a".to_string();
            let owned_list = vec!["a".to_string(), "b".to_string()];

            assert_eq!(
                build(QueryBuilder::insert().aliases(&owned).ids(1).query()),
                expected,
                "&String"
            );
            assert_eq!(
                build(QueryBuilder::insert().aliases(["a", "b"]).ids(1).query()),
                expected2,
                "[&str; 2]"
            );
            assert_eq!(
                build(
                    QueryBuilder::insert()
                        .aliases(vec!["a", "b"])
                        .ids(1)
                        .query()
                ),
                expected2,
                "Vec<&str>"
            );
            assert_eq!(
                build(QueryBuilder::insert().aliases(&owned_list).ids(1).query()),
                expected2,
                "&Vec<String>"
            );
            assert_eq!(
                build(
                    QueryBuilder::insert()
                        .aliases(&["a", "b"][..])
                        .ids(1)
                        .query()
                ),
                expected2,
                "&[&str]"
            );
        }

        #[test]
        fn aliases_empty_should_keep_the_empty_alias_and_the_empty_list() {
            assert_eq!(
                QueryBuilder::insert().aliases("").ids(1).query().aliases,
                vec![String::new()]
            );
            assert_eq!(
                QueryBuilder::insert()
                    .aliases(Vec::<String>::new())
                    .ids(1)
                    .query()
                    .aliases,
                Vec::<String>::new()
            );
        }
    }

    mod nodes {
        use super::*;

        #[test]
        fn nodes_count_boundaries_should_be_kept_verbatim() {
            for count in [0, 1, u64::MAX] {
                assert_eq!(
                    QueryBuilder::insert().nodes().count(count).query(),
                    InsertNodesQuery {
                        count,
                        values: QueryValues::Single(vec![]),
                        aliases: vec![],
                        ids: ids(&[]),
                    },
                    "count: {count}"
                );
            }
        }
    }
}

mod insert_aliases {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_should_accept_every_query_ids_source() {
            check_ids_kinds!(|ids: QueryIds| QueryBuilder::insert()
                .aliases("x")
                .ids(ids)
                .query()
                .ids);
        }
    }
}

mod remove {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_should_accept_every_query_ids_source() {
            check_ids_kinds!(|ids: QueryIds| QueryBuilder::remove().ids(ids).query().0);
        }
    }
}

mod select {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_should_accept_every_query_ids_source() {
            check_ids_kinds!(|ids: QueryIds| QueryBuilder::select().ids(ids).query().ids);
        }
    }
}

mod select_values {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_should_accept_every_query_ids_source() {
            check_ids_kinds!(|ids: QueryIds| QueryBuilder::select()
                .values(["k"])
                .ids(ids)
                .query()
                .ids);
        }
    }
}

mod select_keys {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_should_accept_every_query_ids_source() {
            check_ids_kinds!(|ids: QueryIds| QueryBuilder::select().keys().ids(ids).query().0);
        }
    }
}

mod search_from {
    use super::*;

    mod limit {
        use super::*;

        #[test]
        fn limit_boundaries_should_be_kept_verbatim() {
            for limit in [0, 1, u64::MAX] {
                assert_eq!(
                    QueryBuilder::search().from(1).limit(limit).query().limit,
                    limit,
                    "limit: {limit}"
                );
            }
        }
    }

    mod offset {
        use super::*;

        #[test]
        fn offset_boundaries_should_be_kept_verbatim() {
            for offset in [0, 1, u64::MAX] {
                assert_eq!(
                    QueryBuilder::search().from(1).offset(offset).query().offset,
                    offset,
                    "offset: {offset}"
                );
            }
        }
    }
}
