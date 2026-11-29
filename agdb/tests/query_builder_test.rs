#![cfg(all(feature = "derive", feature = "serde"))]

use agdb::Amend;
use agdb::BitwiseOp;
use agdb::Comparison;
use agdb::CountComparison;
use agdb::DbElement;
use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::DbKeyValue;
use agdb::DbType;
use agdb::DbValue;
use agdb::InsertAliasesQuery;
use agdb::InsertEdgesQuery;
use agdb::InsertIndexQuery;
use agdb::InsertNodesQuery;
use agdb::InsertValuesQuery;
use agdb::KeyValueComparison;
use agdb::QueryBuilder;
use agdb::QueryCondition;
use agdb::QueryConditionData;
use agdb::QueryConditionLogic;
use agdb::QueryConditionModifier;
use agdb::QueryId;
use agdb::QueryIds;
use agdb::QueryType;
use agdb::QueryValues;
use agdb::RemoveAliasesQuery;
use agdb::RemoveIndexQuery;
use agdb::RemoveQuery;
use agdb::RemoveValuesQuery;
use agdb::SearchQuery;
use agdb::SearchQueryAlgorithm;
use agdb::SelectAliasesQuery;
use agdb::SelectAllAliasesQuery;
use agdb::SelectAllEdgeCountQuery;
use agdb::SelectEdgeCountQuery;
use agdb::SelectIndexesQuery;
use agdb::SelectKeyCountQuery;
use agdb::SelectKeysQuery;
use agdb::SelectNodeCountQuery;
use agdb::SelectValuesQuery;

#[derive(Default, DbType)]
struct T {
    db_id: Option<QueryId>,
    value1: String,
    value2: i64,
}

#[derive(DbElement)]
struct E {
    value: i64,
}

mod insert_aliases {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_alias_id_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().aliases("a").ids(1).query()),
                QueryType::InsertAlias(InsertAliasesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    aliases: vec!["a".to_string()]
                })
            );
        }

        #[test]
        fn ids_alias_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().aliases("a").ids("b").query()),
                QueryType::InsertAlias(InsertAliasesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Alias("b".to_string())]),
                    aliases: vec!["a".to_string()]
                })
            );
        }

        #[test]
        fn ids_aliases_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .aliases(["a", "b"])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertAlias(InsertAliasesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    aliases: vec!["a".to_string(), "b".to_string()]
                })
            );
        }

        #[test]
        fn ids_aliases_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .aliases(["a", "b"])
                        .ids(QueryBuilder::search().from(1).where_().node().query())
                        .query()
                ),
                QueryType::InsertAlias(InsertAliasesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    aliases: vec!["a".to_string(), "b".to_string()]
                })
            );
        }
    }
}

mod r#where {
    use super::*;

    mod node {
        use super::*;

        #[test]
        fn node_insert_aliases_search_from_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .aliases(["a", "b"])
                        .search()
                        .from(1)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::InsertAlias(InsertAliasesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    aliases: vec!["a".to_string(), "b".to_string()]
                })
            );
        }

        #[test]
        fn node_select_search_from_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .search()
                        .from("a")
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn node_select_elements_search_from_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .elements::<E>()
                        .search()
                        .from(1)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![DbValue::String("value".to_string())],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![
                            QueryCondition {
                                logic: QueryConditionLogic::And,
                                modifier: QueryConditionModifier::None,
                                data: QueryConditionData::Node
                            },
                            QueryCondition {
                                logic: QueryConditionLogic::And,
                                modifier: QueryConditionModifier::None,
                                data: QueryConditionData::KeyValue(KeyValueComparison {
                                    key: DbValue::String("db_element_id".to_string()),
                                    value: Comparison::Equal(DbValue::String("E".to_string()))
                                })
                            }
                        ],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn node_search_from_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).where_().node().query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_from_order_by_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_from_limit_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .limit(1)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_from_offset_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .offset(1)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 1,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_to_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().to(1).where_().node().query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_to_order_by_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .to(1)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Node
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance {
        use super::*;

        #[test]
        fn distance_search_from_where_distance_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance(CountComparison::LessThan(3))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::LessThan(3))
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn distance_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance(CountComparison::Equal(2))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::Equal(2))
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn distance_search_from_where_key_value_comparisons_distance_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .value(Comparison::GreaterThan(1.into()))
                        .and()
                        .key("k")
                        .value(Comparison::GreaterThanOrEqual(2.into()))
                        .and()
                        .key("k")
                        .value(Comparison::LessThan(3.into()))
                        .and()
                        .key("k")
                        .value(Comparison::LessThanOrEqual(4.into()))
                        .and()
                        .key("k")
                        .value(Comparison::NotEqual(5.into()))
                        .and()
                        .distance(CountComparison::LessThanOrEqual(2))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::GreaterThan(DbValue::I64(1))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::GreaterThanOrEqual(DbValue::I64(2))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::LessThan(DbValue::I64(3))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::LessThanOrEqual(DbValue::I64(4))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::NotEqual(DbValue::I64(5))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Distance(CountComparison::LessThanOrEqual(2))
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn distance_search_from_where_node_and_distance_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .and()
                        .distance(CountComparison::GreaterThanOrEqual(3))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Distance(
                                CountComparison::GreaterThanOrEqual(3)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod neighbor {
        use super::*;

        #[test]
        fn neighbor_search_from_where_neighbor_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).where_().neighbor().query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::Equal(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod element {
        use super::*;

        #[test]
        fn element_search_from_where_element_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .element::<T>()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Keys(vec![
                            DbValue::String("value1".to_string()),
                            DbValue::String("value2".to_string())
                        ])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn element_id_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .element::<E>()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("db_element_id".to_string()),
                            value: Comparison::Equal(DbValue::String("E".to_string()))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge {
        use super::*;

        #[test]
        fn edge_search_from_where_edge_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).where_().edge().query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Edge
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn edge_search_from_where_node_or_edge_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .edge()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Edge
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count {
        use super::*;

        #[test]
        fn edge_count_search_from_where_edge_count_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count(CountComparison::GreaterThan(2))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::GreaterThan(2))
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn edge_count_u64_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::Equal(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from {
        use super::*;

        #[test]
        fn edge_count_from_search_from_where_edge_count_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::Equal(1))
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn edge_count_from_u64_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::Equal(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to {
        use super::*;

        #[test]
        fn edge_count_to_u64_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::Equal(2))
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn edge_count_to_search_from_where_edge_count_to_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to(CountComparison::NotEqual(1))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::NotEqual(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod keys {
        use super::*;

        #[test]
        fn keys_search_from_where_keys_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .keys(["k1", "k2"])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Keys(vec![
                            DbValue::String("k1".to_string()),
                            DbValue::String("k2".to_string())
                        ])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn keys_search_from_where_not_keys_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .not()
                        .keys(["k1", "k2"])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::Not,
                        data: QueryConditionData::Keys(vec![
                            DbValue::String("k1".to_string()),
                            DbValue::String("k2".to_string())
                        ])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn keys_search_from_where_beyond_keys_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .beyond()
                        .keys(["k"])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::Beyond,
                        data: QueryConditionData::Keys(vec![DbValue::String("k".to_string())])
                    }],
                    reverse: false
                })
            );
        }
    }

    mod ids {
        use super::*;

        #[test]
        fn ids_search_from_where_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).where_().ids([1, 2]).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Ids(vec![
                            QueryId::Id(DbId(1)),
                            QueryId::Id(DbId(2))
                        ])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .ids(QueryBuilder::search().from(2).query())
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Ids(vec![])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn ids_search_from_where_not_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .not()
                        .ids([1, 2])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::Not,
                        data: QueryConditionData::Ids(vec![
                            QueryId::Id(DbId(1)),
                            QueryId::Id(DbId(2))
                        ])
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn ids_search_from_where_not_beyond_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .not_beyond()
                        .ids("a")
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::NotBeyond,
                        data: QueryConditionData::Ids(vec![QueryId::Alias("a".to_string())])
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance_greater_than {
        use super::*;

        #[test]
        fn distance_greater_than_search_from_where_distance_greater_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance_greater_than(3)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::GreaterThan(3))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance_greater_than_or_equal {
        use super::*;

        #[test]
        fn distance_greater_than_or_equal_search_from_where_distance_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance_greater_than_or_equal(3)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::GreaterThanOrEqual(3))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance_less_than {
        use super::*;

        #[test]
        fn distance_less_than_search_from_where_distance_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance_less_than(3)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::LessThan(3))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance_less_than_or_equal {
        use super::*;

        #[test]
        fn distance_less_than_or_equal_search_from_where_distance_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance_less_than_or_equal(3)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::LessThanOrEqual(3))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod distance_not_equal {
        use super::*;

        #[test]
        fn distance_not_equal_search_from_where_distance_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .distance_not_equal(3)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::Distance(CountComparison::NotEqual(3))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_greater_than {
        use super::*;

        #[test]
        fn edge_count_greater_than_search_from_where_edge_count_greater_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_greater_than(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::GreaterThan(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_greater_than_or_equal_search_from_where_edge_count_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_greater_than_or_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::GreaterThanOrEqual(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_less_than {
        use super::*;

        #[test]
        fn edge_count_less_than_search_from_where_edge_count_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_less_than(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::LessThan(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_less_than_or_equal_search_from_where_edge_count_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_less_than_or_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::LessThanOrEqual(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_not_equal {
        use super::*;

        #[test]
        fn edge_count_not_equal_search_from_where_edge_count_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_not_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCount(CountComparison::NotEqual(2))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_greater_than {
        use super::*;

        #[test]
        fn edge_count_from_greater_than_search_from_where_edge_count_from_greater_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from_greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::GreaterThan(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_from_greater_than_or_equal_search_from_where_edge_count_from_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from_greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(
                            CountComparison::GreaterThanOrEqual(1)
                        )
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_less_than {
        use super::*;

        #[test]
        fn edge_count_from_less_than_search_from_where_edge_count_from_less_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from_less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::LessThan(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_from_less_than_or_equal_search_from_where_edge_count_from_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from_less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::LessThanOrEqual(
                            1
                        ))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_not_equal {
        use super::*;

        #[test]
        fn edge_count_from_not_equal_search_from_where_edge_count_from_not_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_from_not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountFrom(CountComparison::NotEqual(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_greater_than {
        use super::*;

        #[test]
        fn edge_count_to_greater_than_search_from_where_edge_count_to_greater_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to_greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::GreaterThan(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_to_greater_than_or_equal_search_from_where_edge_count_to_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to_greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::GreaterThanOrEqual(
                            1
                        ))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_less_than {
        use super::*;

        #[test]
        fn edge_count_to_less_than_search_from_where_edge_count_to_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to_less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::LessThan(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_to_less_than_or_equal_search_from_where_edge_count_to_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to_less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::LessThanOrEqual(1))
                    }],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_not_equal {
        use super::*;

        #[test]
        fn edge_count_to_not_equal_search_from_where_edge_count_to_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .edge_count_to_not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::EdgeCountTo(CountComparison::NotEqual(1))
                    }],
                    reverse: false
                })
            );
        }
    }
}

mod insert_edges_from {
    use super::*;

    mod to {
        use super::*;

        #[test]
        fn to_id_id_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().edges().from(1).to(2).query()),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_alias_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().edges().from("a").to("b").query()),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Alias("a".to_string())]),
                    to: QueryIds::Ids(vec![QueryId::Alias("b".to_string())]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_alias_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().edges().from("a").to([1, 2]).query()),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Alias("a".to_string())]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2)), QueryId::Id(DbId(3))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_search_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from(QueryBuilder::search().from("a").where_().node().query())
                        .to(QueryBuilder::search().from("b").where_().node().query())
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    to: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("b".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_edge_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().edges().ids(-3).from(1).to(2).query()),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(-3))]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .ids([-3, -4])
                        .from(1)
                        .to(2)
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(-3)), QueryId::Id(DbId(-4))]),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }

        #[test]
        fn to_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .ids(QueryBuilder::search().from(1).where_().edge().query())
                        .from(1)
                        .to(2)
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2))]),
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Edge
                        }],
                        reverse: false
                    }),
                    values: QueryValues::Single(vec![]),
                    each: false
                })
            );
        }
    }
}

mod insert_edges_from_to {
    use super::*;

    mod each {
        use super::*;

        #[test]
        fn each_insert_edges_from_to_each_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .each()
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2)), QueryId::Id(DbId(3))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![]),
                    each: true
                })
            );
        }
    }

    mod values {
        use super::*;

        #[test]
        fn values_alias_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from("a")
                        .to([1, 2])
                        .values([[("k", 1).into()], [("k", 2).into()]])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Alias("a".to_string())]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    each: false
                })
            );
        }

        #[test]
        fn values_search_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from(QueryBuilder::search().from("a").where_().node().query())
                        .to(QueryBuilder::search().from("b").where_().node().query())
                        .values([[("k", 1).into()], [("k", 2).into()]])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    to: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("b".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    each: false
                })
            );
        }
    }

    mod values_uniform {
        use super::*;

        #[test]
        fn values_uniform_alias_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from("a")
                        .to([1, 2])
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Alias("a".to_string())]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    each: false
                })
            );
        }

        #[test]
        fn values_uniform_search_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from(QueryBuilder::search().from("a").where_().node().query())
                        .to(QueryBuilder::search().from("b").where_().node().query())
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    to: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("b".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }],
                        reverse: false
                    }),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    each: false
                })
            );
        }
    }
}

mod insert_edges_each {
    use super::*;

    mod values {
        use super::*;

        #[test]
        fn values_insert_edges_from_to_each_values_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .each()
                        .values([[("k", 1).into()], [("k", 2).into()]])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2)), QueryId::Id(DbId(3))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    each: true
                })
            );
        }
    }

    mod values_uniform {
        use super::*;

        #[test]
        fn values_uniform_insert_edges_from_to_each_values_uniform_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .edges()
                        .from([1, 2])
                        .to([2, 3])
                        .each()
                        .values_uniform([("k", 1).into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertEdges(InsertEdgesQuery {
                    from: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    to: QueryIds::Ids(vec![QueryId::Id(DbId(2)), QueryId::Id(DbId(3))]),
                    ids: QueryIds::Ids(vec![]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    each: true
                })
            );
        }
    }
}

mod insert {
    use super::*;

    mod index {
        use super::*;

        #[test]
        fn index_insert_index_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().index("key").query()),
                QueryType::InsertIndex(InsertIndexQuery(DbValue::String("key".to_string())))
            );
        }
    }

    mod element {
        use super::*;

        #[test]
        fn element_insert_element_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().element(T::default()).query()),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(0))]),
                    values: QueryValues::Multi(vec![vec![
                        DbKeyValue {
                            key: DbValue::String("value1".to_string()),
                            value: DbValue::String("".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::String("value2".to_string()),
                            value: DbValue::I64(0)
                        }
                    ]]),
                    amend: Amend::None
                })
            );
        }
    }

    mod elements {
        use super::*;

        #[test]
        fn elements_insert_elements_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .elements(&[T::default(), T::default()])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(0)), QueryId::Id(DbId(0))]),
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(0)
                            }
                        ],
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(0)
                            }
                        ]
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn elements_db_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .elements(&[
                            T {
                                db_id: Some(QueryId::Id(DbId(42))),
                                value1: "a".to_string(),
                                value2: 1
                            },
                            T {
                                db_id: Some(QueryId::Alias("users".to_string())),
                                value1: "b".to_string(),
                                value2: 2
                            }
                        ])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![
                        QueryId::Id(DbId(42)),
                        QueryId::Alias("users".to_string())
                    ]),
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("a".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(1)
                            }
                        ],
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("b".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(2)
                            }
                        ]
                    ]),
                    amend: Amend::None
                })
            );
        }
    }
}

mod insert_nodes {
    use super::*;

    mod count {
        use super::*;

        #[test]
        fn count_insert_nodes_count_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().count(2).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 2,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }

    mod aliases {
        use super::*;

        #[test]
        fn aliases_insert_nodes_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().aliases(["a", "b"]).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Single(vec![]),
                    aliases: vec!["a".to_string(), "b".to_string()],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }

    mod values {
        use super::*;

        #[test]
        fn values_insert_nodes_values_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .values([[("k", 1).into()], [("k", 2).into()]])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }

        #[test]
        fn values_element_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().values(T::default()).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Multi(vec![vec![
                        DbKeyValue {
                            key: DbValue::String("value1".to_string()),
                            value: DbValue::String("".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::String("value2".to_string()),
                            value: DbValue::I64(0)
                        }
                    ]]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }

        #[test]
        fn values_elements_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .values([T::default(), T::default()])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(0)
                            }
                        ],
                        vec![
                            DbKeyValue {
                                key: DbValue::String("value1".to_string()),
                                value: DbValue::String("".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::String("value2".to_string()),
                                value: DbValue::I64(0)
                            }
                        ]
                    ]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }
}

mod insert_nodes_count {
    use super::*;

    mod values_uniform {
        use super::*;

        #[test]
        fn values_uniform_insert_nodes_count_values_uniform_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .count(2)
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 2,
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }
}

mod insert_nodes_aliases {
    use super::*;

    mod values {
        use super::*;

        #[test]
        fn values_insert_nodes_aliases_values_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["a", "b"])
                        .values([[("k", 1).into()], [("k", 2).into()]])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    aliases: vec!["a".to_string(), "b".to_string()],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }

    mod values_uniform {
        use super::*;

        #[test]
        fn values_uniform_insert_nodes_aliases_values_uniform_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .aliases(["a", "b"])
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    aliases: vec!["a".to_string(), "b".to_string()],
                    ids: QueryIds::Ids(vec![])
                })
            );
        }
    }
}

mod insert_nodes_ids {
    use super::*;

    mod count {
        use super::*;

        #[test]
        fn count_id_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().ids(1).count(1).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 1,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))])
                })
            );
        }

        #[test]
        fn count_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().ids([1, 2]).count(1).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 1,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                })
            );
        }

        #[test]
        fn count_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().ids("a").count(1).query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 1,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Alias("a".to_string())])
                })
            );
        }

        #[test]
        fn count_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .ids(["a", "b"])
                        .count(1)
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 1,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![
                        QueryId::Alias("a".to_string()),
                        QueryId::Alias("b".to_string())
                    ])
                })
            );
        }

        #[test]
        fn count_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .ids(QueryBuilder::search().from(1).query())
                        .count(1)
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 1,
                    values: QueryValues::Single(vec![]),
                    aliases: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }
    }

    mod aliases {
        use super::*;

        #[test]
        fn aliases_insert_nodes_ids_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::insert().nodes().ids("a").aliases("a").query()),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Single(vec![]),
                    aliases: vec!["a".to_string()],
                    ids: QueryIds::Ids(vec![QueryId::Alias("a".to_string())])
                })
            );
        }
    }

    mod values {
        use super::*;

        #[test]
        fn values_insert_nodes_ids_values_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .ids([1, 2])
                        .values([[("k", "v").into()], [(1, 10).into()]])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        }],
                        vec![DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }]
                    ]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                })
            );
        }
    }

    mod values_uniform {
        use super::*;

        #[test]
        fn values_uniform_insert_nodes_ids_values_uniform_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .nodes()
                        .ids([1, 2])
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .query()
                ),
                QueryType::InsertNodes(InsertNodesQuery {
                    count: 0,
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    aliases: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                })
            );
        }
    }
}

mod insert_values {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_insert_values_ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values([
                            vec![("k", "v").into(), (1, 10).into()],
                            vec![("k", 2).into()]
                        ])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("k".to_string()),
                                value: DbValue::String("v".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::I64(1),
                                value: DbValue::I64(10)
                            }
                        ],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values([
                            vec![("k", "v").into(), (1, 10).into()],
                            vec![("k", 2).into()]
                        ])
                        .ids(QueryBuilder::search().from("a").query())
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("k".to_string()),
                                value: DbValue::String("v".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::I64(1),
                                value: DbValue::I64(10)
                            }
                        ],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_uniform_ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_uniform_ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .ids(QueryBuilder::search().from("a").query())
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_uniform_element_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform(T::default())
                        .ids(1)
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("value1".to_string()),
                            value: DbValue::String("".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::String("value2".to_string()),
                            value: DbValue::I64(0)
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_uniform_converted_values_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform([
                            ("bool", true).into(),
                            ("false", false).into(),
                            ("strs", vec!["a", "b"]).into(),
                            ("bools", vec![true, false]).into(),
                            ("ints", vec![1_i64, 2]).into(),
                            ("floats", vec![1.5, 2.5]).into(),
                            ("value", DbValue::U64(1)).into(),
                            ("id", QueryId::Id(DbId(1))).into(),
                            ("alias", QueryId::Alias("a".to_string())).into()
                        ])
                        .ids(1)
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("bool".to_string()),
                            value: DbValue::U64(1)
                        },
                        DbKeyValue {
                            key: DbValue::String("false".to_string()),
                            value: DbValue::U64(0)
                        },
                        DbKeyValue {
                            key: DbValue::String("strs".to_string()),
                            value: DbValue::VecString(vec!["a".to_string(), "b".to_string()])
                        },
                        DbKeyValue {
                            key: DbValue::String("bools".to_string()),
                            value: DbValue::VecU64(vec![1, 0])
                        },
                        DbKeyValue {
                            key: DbValue::String("ints".to_string()),
                            value: DbValue::VecI64(vec![1, 2])
                        },
                        DbKeyValue {
                            key: DbValue::String("floats".to_string()),
                            value: DbValue::VecF64(vec![1.5.into(), 2.5.into()])
                        },
                        DbKeyValue {
                            key: DbValue::String("value".to_string()),
                            value: DbValue::U64(1)
                        },
                        DbKeyValue {
                            key: DbValue::String("id".to_string()),
                            value: DbValue::I64(1)
                        },
                        DbKeyValue {
                            key: DbValue::String("alias".to_string()),
                            value: DbValue::String("a".to_string())
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_values_uniform_db_values_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform([
                            ("bytes", DbValue::Bytes(vec![1])).into(),
                            ("float", DbValue::F64(1.5.into())).into(),
                            ("u64s", DbValue::VecU64(vec![1])).into(),
                            ("f64s", DbValue::VecF64(vec![1.5.into()])).into(),
                            ("strings", DbValue::VecString(vec!["a".to_string()])).into(),
                            ("values", DbValue::VecDbValue(vec![DbValue::I64(1)])).into()
                        ])
                        .ids(1)
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))]),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("bytes".to_string()),
                            value: DbValue::Bytes(vec![1])
                        },
                        DbKeyValue {
                            key: DbValue::String("float".to_string()),
                            value: DbValue::F64(1.5.into())
                        },
                        DbKeyValue {
                            key: DbValue::String("u64s".to_string()),
                            value: DbValue::VecU64(vec![1])
                        },
                        DbKeyValue {
                            key: DbValue::String("f64s".to_string()),
                            value: DbValue::VecF64(vec![1.5.into()])
                        },
                        DbKeyValue {
                            key: DbValue::String("strings".to_string()),
                            value: DbValue::VecString(vec!["a".to_string()])
                        },
                        DbKeyValue {
                            key: DbValue::String("values".to_string()),
                            value: DbValue::VecDbValue(vec![DbValue::I64(1)])
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn ids_insert_amend_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::Add
                })
            );
        }

        #[test]
        fn ids_insert_amend_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::Add
                })
            );
        }

        #[test]
        fn ids_insert_amend_or_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_or([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::AddBitwise(BitwiseOp::Or)
                })
            );
        }

        #[test]
        fn ids_insert_amend_or_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_or_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::AddBitwise(BitwiseOp::Or)
                })
            );
        }

        #[test]
        fn ids_insert_amend_and_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_and([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::AddBitwise(BitwiseOp::And)
                })
            );
        }

        #[test]
        fn ids_insert_amend_and_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_and_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::AddBitwise(BitwiseOp::And)
                })
            );
        }

        #[test]
        fn ids_insert_amend_xor_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_xor([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::AddBitwise(BitwiseOp::Xor)
                })
            );
        }

        #[test]
        fn ids_insert_amend_xor_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .amend_xor_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::AddBitwise(BitwiseOp::Xor)
                })
            );
        }

        #[test]
        fn ids_remove_amend_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::Remove
                })
            );
        }

        #[test]
        fn ids_remove_amend_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::Remove
                })
            );
        }

        #[test]
        fn ids_remove_amend_or_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_or([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::RemoveBitwise(BitwiseOp::Or)
                })
            );
        }

        #[test]
        fn ids_remove_amend_or_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_or_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::RemoveBitwise(BitwiseOp::Or)
                })
            );
        }

        #[test]
        fn ids_remove_amend_and_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_and([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::RemoveBitwise(BitwiseOp::And)
                })
            );
        }

        #[test]
        fn ids_remove_amend_and_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_and_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::RemoveBitwise(BitwiseOp::And)
                })
            );
        }

        #[test]
        fn ids_remove_amend_xor_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_xor([[("k", 1).into()], [("k", 2).into()]])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Multi(vec![
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(1)
                        }],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::RemoveBitwise(BitwiseOp::Xor)
                })
            );
        }

        #[test]
        fn ids_remove_amend_xor_uniform_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_xor_uniform([("k", 1).into()])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::RemoveBitwise(BitwiseOp::Xor)
                })
            );
        }
    }
}

mod search {
    use super::*;

    mod from {
        use super::*;

        #[test]
        fn from_insert_values_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values([
                            vec![("k", "v").into(), (1, 10).into()],
                            vec![("k", 2).into()]
                        ])
                        .search()
                        .from("a")
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    values: QueryValues::Multi(vec![
                        vec![
                            DbKeyValue {
                                key: DbValue::String("k".to_string()),
                                value: DbValue::String("v".to_string())
                            },
                            DbKeyValue {
                                key: DbValue::I64(1),
                                value: DbValue::I64(10)
                            }
                        ],
                        vec![DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::I64(2)
                        }]
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn from_insert_values_uniform_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::insert()
                        .values_uniform([("k", "v").into(), (1, 10).into()])
                        .search()
                        .from("a")
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    values: QueryValues::Single(vec![
                        DbKeyValue {
                            key: DbValue::String("k".to_string()),
                            value: DbValue::String("v".to_string())
                        },
                        DbKeyValue {
                            key: DbValue::I64(1),
                            value: DbValue::I64(10)
                        }
                    ]),
                    amend: Amend::None
                })
            );
        }

        #[test]
        fn from_remove_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().search().from("a").query()),
                QueryType::Remove(RemoveQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }

        #[test]
        fn from_remove_values_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .values(["k1", "k2"])
                        .search()
                        .from("a")
                        .query()
                ),
                QueryType::RemoveValues(RemoveValuesQuery(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k1".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                }))
            );
        }

        #[test]
        fn from_remove_amend_uniform_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .amend_uniform([("k", 1).into()])
                        .search()
                        .from("a")
                        .query()
                ),
                QueryType::InsertValues(InsertValuesQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    values: QueryValues::Single(vec![DbKeyValue {
                        key: DbValue::String("k".to_string()),
                        value: DbValue::I64(1)
                    }]),
                    amend: Amend::Remove
                })
            );
        }

        #[test]
        fn from_select_aliases_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().aliases().search().from(1).query()),
                QueryType::SelectAliases(SelectAliasesQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }

        #[test]
        fn from_select_edge_count_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().edge_count().search().from(1).query()),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    from: true,
                    to: true
                })
            );
        }

        #[test]
        fn from_select_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().search().from(1).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn from_select_keys_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().keys().search().from(1).query()),
                QueryType::SelectKeys(SelectKeysQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }

        #[test]
        fn from_select_key_count_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().key_count().search().from(1).query()),
                QueryType::SelectKeyCount(SelectKeyCountQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }

        #[test]
        fn from_select_values_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .values(["k", "k2"])
                        .search()
                        .from(1)
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn from_select_elements_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .elements::<E>()
                        .search()
                        .from(1)
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![DbValue::String("value".to_string())],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("db_element_id".to_string()),
                                value: Comparison::Equal(DbValue::String("E".to_string()))
                            })
                        }],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn from_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from("a").query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod to {
        use super::*;

        #[test]
        fn to_select_search_to_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().search().to(1).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(0)),
                        destination: QueryId::Id(DbId(1)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn to_search_to_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().to(1).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod elements {
        use super::*;

        #[test]
        fn elements_search_elements_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().elements().query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Elements,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod remove {
    use super::*;

    mod aliases {
        use super::*;

        #[test]
        fn aliases_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().aliases("a").query()),
                QueryType::RemoveAliases(RemoveAliasesQuery(vec!["a".to_string()]))
            );
        }

        #[test]
        fn aliases_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().aliases(["a", "b"]).query()),
                QueryType::RemoveAliases(RemoveAliasesQuery(vec![
                    "a".to_string(),
                    "b".to_string()
                ]))
            );
        }
    }

    mod ids {
        use super::*;

        #[test]
        fn ids_id_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().ids(1).query()),
                QueryType::Remove(RemoveQuery(QueryIds::Ids(vec![QueryId::Id(DbId(1))])))
            );
        }

        #[test]
        fn ids_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().ids("a").query()),
                QueryType::Remove(RemoveQuery(QueryIds::Ids(vec![QueryId::Alias(
                    "a".to_string()
                )])))
            );
        }

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().ids([1, 2]).query()),
                QueryType::Remove(RemoveQuery(QueryIds::Ids(vec![
                    QueryId::Id(DbId(1)),
                    QueryId::Id(DbId(2))
                ])))
            );
        }

        #[test]
        fn ids_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().ids(["a", "b"]).query()),
                QueryType::Remove(RemoveQuery(QueryIds::Ids(vec![
                    QueryId::Alias("a".to_string()),
                    QueryId::Alias("b".to_string())
                ])))
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .ids(QueryBuilder::search().from("a").query())
                        .query()
                ),
                QueryType::Remove(RemoveQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }
    }

    mod index {
        use super::*;

        #[test]
        fn index_remove_index_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::remove().index("key").query()),
                QueryType::RemoveIndex(RemoveIndexQuery(DbValue::String("key".to_string())))
            );
        }
    }
}

mod remove_values {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .values(["k1", "k2"])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::RemoveValues(RemoveValuesQuery(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k1".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                }))
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::remove()
                        .values(["k1", "k2"])
                        .ids(QueryBuilder::search().from("a").query())
                        .query()
                ),
                QueryType::RemoveValues(RemoveValuesQuery(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k1".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                }))
            );
        }
    }
}

mod select_aliases {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().aliases().ids([1, 2]).query()),
                QueryType::SelectAliases(SelectAliasesQuery(QueryIds::Ids(vec![
                    QueryId::Id(DbId(1)),
                    QueryId::Id(DbId(2))
                ])))
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .aliases()
                        .ids(QueryBuilder::search().from(1).query())
                        .query()
                ),
                QueryType::SelectAliases(SelectAliasesQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }
    }
}

mod select {
    use super::*;

    mod aliases {
        use super::*;

        #[test]
        fn aliases_select_aliases_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().aliases().query()),
                QueryType::SelectAllAliases(SelectAllAliasesQuery {})
            );
        }
    }

    mod edge_count {
        use super::*;

        #[test]
        fn edge_count_select_edge_count_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().edge_count().query()),
                QueryType::SelectAllEdgeCount(SelectAllEdgeCountQuery {})
            );
        }
    }

    mod ids {
        use super::*;

        #[test]
        fn ids_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().ids("a").query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Alias("a".to_string())])
                })
            );
        }

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().ids([1, 2]).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                })
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .ids(QueryBuilder::search().from(1).query())
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn ids_query_id_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .ids(QueryId::Alias("a".to_string()))
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Alias("a".to_string())])
                })
            );
        }

        #[test]
        fn ids_query_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .ids(QueryIds::Ids(vec![
                            QueryId::Id(DbId(1)),
                            QueryId::Alias("a".to_string())
                        ]))
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Alias("a".to_string())])
                })
            );
        }

        #[test]
        fn ids_query_ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .ids(QueryIds::Search(SearchQuery {
                            algorithm: SearchQueryAlgorithm::BreadthFirst,
                            origin: QueryId::Id(DbId(1)),
                            destination: QueryId::Id(DbId(0)),
                            limit: 0,
                            offset: 0,
                            order_by: vec![],
                            conditions: vec![],
                            reverse: false
                        }))
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }
    }

    mod indexes {
        use super::*;

        #[test]
        fn indexes_select_indexes_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().indexes().query()),
                QueryType::SelectIndexes(SelectIndexesQuery {})
            );
        }
    }

    mod node_count {
        use super::*;

        #[test]
        fn node_count_select_node_count_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().node_count().query()),
                QueryType::SelectNodeCount(SelectNodeCountQuery {})
            );
        }
    }
}

mod select_edge_count {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_select_edge_count_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().edge_count().ids([1, 2]).query()),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    from: true,
                    to: true
                })
            );
        }
    }
}

mod select_directed_edge_count {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_select_edge_count_from_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().edge_count_from().ids([1, 2]).query()),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    from: true,
                    to: false
                })
            );
        }

        #[test]
        fn ids_select_edge_count_to_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().edge_count_to().ids([1, 2]).query()),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))]),
                    from: false,
                    to: true
                })
            );
        }
    }

    mod search {
        use super::*;

        #[test]
        fn search_select_edge_count_from_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .edge_count_from()
                        .search()
                        .from(1)
                        .query()
                ),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    from: true,
                    to: false
                })
            );
        }

        #[test]
        fn search_select_edge_count_to_search_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .edge_count_to()
                        .search()
                        .from(1)
                        .query()
                ),
                QueryType::SelectEdgeCount(SelectEdgeCountQuery {
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    }),
                    from: false,
                    to: true
                })
            );
        }
    }
}

mod search_index {
    use super::*;

    mod value {
        use super::*;

        #[test]
        fn value_select_search_index_value_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .search()
                        .index("age")
                        .value(20)
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::Index,
                        origin: QueryId::Id(DbId(0)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        }],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn value_search_index_value_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().index("age").value(20).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("age".to_string()),
                            value: Comparison::Equal(DbValue::I64(20))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }
}

mod search_from {
    use super::*;

    mod limit {
        use super::*;

        #[test]
        fn limit_select_search_from_limit_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().search().from("a").limit(10).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 10,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn limit_search_from_limit_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).limit(5).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod offset {
        use super::*;

        #[test]
        fn offset_select_search_from_offset_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().search().from("a").offset(10).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 10,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn offset_search_from_offset_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).offset(10).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 10,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod order_by {
        use super::*;

        #[test]
        fn order_by_select_search_from_order_by_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .search()
                        .from("a")
                        .order_by(DbKeyOrder::Desc("age".into()))
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Alias("a".to_string()),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![DbKeyOrder::Desc(DbValue::String("age".to_string()))],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn order_by_search_from_order_by_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .order_by([
                            DbKeyOrder::Desc("age".into()),
                            DbKeyOrder::Asc("name".into())
                        ])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![
                        DbKeyOrder::Desc(DbValue::String("age".to_string())),
                        DbKeyOrder::Asc(DbValue::String("name".to_string()))
                    ],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod to {
        use super::*;

        #[test]
        fn to_search_from_to_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from("a").to("b").query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Alias("b".to_string()),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod select_keys {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().keys().ids("a").query()),
                QueryType::SelectKeys(SelectKeysQuery(QueryIds::Ids(vec![QueryId::Alias(
                    "a".to_string()
                )])))
            );
        }

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().keys().ids([1, 2]).query()),
                QueryType::SelectKeys(SelectKeysQuery(QueryIds::Ids(vec![
                    QueryId::Id(DbId(1)),
                    QueryId::Id(DbId(2))
                ])))
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .keys()
                        .ids(QueryBuilder::search().from(1).query())
                        .query()
                ),
                QueryType::SelectKeys(SelectKeysQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }
    }
}

mod select_key_count {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().key_count().ids("a").query()),
                QueryType::SelectKeyCount(SelectKeyCountQuery(QueryIds::Ids(vec![
                    QueryId::Alias("a".to_string())
                ])))
            );
        }

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().key_count().ids([1, 2]).query()),
                QueryType::SelectKeyCount(SelectKeyCountQuery(QueryIds::Ids(vec![
                    QueryId::Id(DbId(1)),
                    QueryId::Id(DbId(2))
                ])))
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .key_count()
                        .ids(QueryBuilder::search().from(1).query())
                        .query()
                ),
                QueryType::SelectKeyCount(SelectKeyCountQuery(QueryIds::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })))
            );
        }
    }
}

mod select_values {
    use super::*;

    mod ids {
        use super::*;

        #[test]
        fn ids_alias_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().values(["k", "k2"]).ids("a").query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Ids(vec![QueryId::Alias("a".to_string())])
                })
            );
        }

        #[test]
        fn ids_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .values(["k", "k2"])
                        .ids([1, 2])
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1)), QueryId::Id(DbId(2))])
                })
            );
        }

        #[test]
        fn ids_search_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .values(["k", "k2"])
                        .ids(QueryBuilder::search().from(1).query())
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("k".to_string()),
                        DbValue::String("k2".to_string())
                    ],
                    ids: QueryIds::Search(SearchQuery {
                        algorithm: SearchQueryAlgorithm::BreadthFirst,
                        origin: QueryId::Id(DbId(1)),
                        destination: QueryId::Id(DbId(0)),
                        limit: 0,
                        offset: 0,
                        order_by: vec![],
                        conditions: vec![],
                        reverse: false
                    })
                })
            );
        }

        #[test]
        fn ids_select_values_int_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().values(1).ids(1).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![DbValue::I64(1)],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))])
                })
            );
        }

        #[test]
        fn ids_select_values_float_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().values(1.5).ids(1).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![DbValue::F64(1.5.into())],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))])
                })
            );
        }

        #[test]
        fn ids_select_values_db_values_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::select()
                        .values(vec![DbValue::String("k".to_string()), DbValue::I64(1)])
                        .ids(1)
                        .query()
                ),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![DbValue::String("k".to_string()), DbValue::I64(1)],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))])
                })
            );
        }

        #[test]
        fn ids_select_element_ids_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::select().element::<T>().ids(1).query()),
                QueryType::SelectValues(SelectValuesQuery {
                    keys: vec![
                        DbValue::String("value1".to_string()),
                        DbValue::String("value2".to_string())
                    ],
                    ids: QueryIds::Ids(vec![QueryId::Id(DbId(1))])
                })
            );
        }
    }
}

mod search_to {
    use super::*;

    mod from {
        use super::*;

        #[test]
        fn from_search_to_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().to("a").from("b").query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("b".to_string()),
                    destination: QueryId::Alias("a".to_string()),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: true
                })
            );
        }
    }

    mod offset {
        use super::*;

        #[test]
        fn offset_search_to_offset_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().to(1).offset(1).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 0,
                    offset: 1,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod limit {
        use super::*;

        #[test]
        fn limit_search_to_limit_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().to(1).limit(1).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 1,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod search_algorithm {
    use super::*;

    mod from {
        use super::*;

        #[test]
        fn from_search_breadth_first_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().breadth_first().from("a").query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }

        #[test]
        fn from_search_depth_first_from_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().depth_first().from("a").query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::DepthFirst,
                    origin: QueryId::Alias("a".to_string()),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod to {
        use super::*;

        #[test]
        fn to_search_depth_first_to_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().depth_first().to(1).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::DepthFirst,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(1)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod search_index_value {
    use super::*;

    mod limit {
        use super::*;

        #[test]
        fn limit_search_index_value_limit_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .limit(5)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("age".to_string()),
                            value: Comparison::Equal(DbValue::I64(20))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod offset {
        use super::*;

        #[test]
        fn offset_search_index_value_offset_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(5)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 5,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("age".to_string()),
                            value: Comparison::Equal(DbValue::I64(20))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod order_by {
        use super::*;

        #[test]
        fn order_by_search_index_value_order_by_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("age".to_string()),
                            value: Comparison::Equal(DbValue::I64(20))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }
}

mod select_index_offset {
    use super::*;

    mod limit {
        use super::*;

        #[test]
        fn limit_search_index_value_offset_limit_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(5)
                        .limit(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 5,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("age".to_string()),
                            value: Comparison::Equal(DbValue::I64(20))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }
}

mod where_filter {
    use super::*;

    mod node {
        use super::*;

        #[test]
        fn node_search_index_value_offset_limit_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(5)
                        .limit(1)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 5,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_index_value_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_index_value_order_by_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_index_value_order_by_offset_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .offset(5)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 5,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_index_value_order_by_limit_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .limit(5)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn node_search_index_value_order_by_offset_limit_where_node_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .order_by([DbKeyOrder::Asc("k".into())])
                        .offset(5)
                        .limit(5)
                        .where_()
                        .node()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 5,
                    order_by: vec![DbKeyOrder::Asc(DbValue::String("k".to_string()))],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod element {
        use super::*;

        #[test]
        fn element_search_index_value_limit_where_element_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .limit(1)
                        .where_()
                        .element::<T>()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Keys(vec![
                                DbValue::String("value1".to_string()),
                                DbValue::String("value2".to_string())
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn element_id_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .limit(1)
                        .where_()
                        .element::<E>()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("db_element_id".to_string()),
                                value: Comparison::Equal(DbValue::String("E".to_string()))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge {
        use super::*;

        #[test]
        fn edge_search_index_value_limit_where_edge_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .limit(1)
                        .where_()
                        .edge()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 1,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Edge
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn edge_search_index_value_where_edge_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Edge
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod keys {
        use super::*;

        #[test]
        fn keys_search_index_value_offset_where_keys_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .offset(5)
                        .where_()
                        .keys(["name", "age"])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 5,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Keys(vec![
                                DbValue::String("name".to_string()),
                                DbValue::String("age".to_string())
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn keys_search_index_value_where_not_keys_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .not()
                        .keys("name")
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::Not,
                            data: QueryConditionData::Keys(vec![DbValue::String(
                                "name".to_string()
                            )])
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod ids {
        use super::*;

        #[test]
        fn ids_search_index_value_where_ids_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .ids([1, 2])
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Ids(vec![
                                QueryId::Id(DbId(1)),
                                QueryId::Id(DbId(2))
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count {
        use super::*;

        #[test]
        fn edge_count_search_index_value_where_edge_count_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(CountComparison::Equal(2))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from {
        use super::*;

        #[test]
        fn edge_count_from_search_index_value_where_edge_count_from_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(CountComparison::Equal(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to {
        use super::*;

        #[test]
        fn edge_count_to_search_index_value_where_edge_count_to_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(CountComparison::Equal(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_greater_than {
        use super::*;

        #[test]
        fn edge_count_greater_than_search_index_value_where_edge_count_greater_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_greater_than(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(CountComparison::GreaterThan(2))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_greater_than_or_equal_search_index_value_where_edge_count_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_greater_than_or_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(
                                CountComparison::GreaterThanOrEqual(2)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_less_than {
        use super::*;

        #[test]
        fn edge_count_less_than_search_index_value_where_edge_count_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_less_than(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(CountComparison::LessThan(2))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_less_than_or_equal_search_index_value_where_edge_count_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_less_than_or_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(CountComparison::LessThanOrEqual(
                                2
                            ))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_not_equal {
        use super::*;

        #[test]
        fn edge_count_not_equal_search_index_value_where_edge_count_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_not_equal(2)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCount(CountComparison::NotEqual(2))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_greater_than {
        use super::*;

        #[test]
        fn edge_count_from_greater_than_search_index_value_where_edge_count_from_greater_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from_greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(CountComparison::GreaterThan(
                                1
                            ))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_from_greater_than_or_equal_search_index_value_where_edge_count_from_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from_greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(
                                CountComparison::GreaterThanOrEqual(1)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_less_than {
        use super::*;

        #[test]
        fn edge_count_from_less_than_search_index_value_where_edge_count_from_less_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from_less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(CountComparison::LessThan(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_from_less_than_or_equal_search_index_value_where_edge_count_from_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from_less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(
                                CountComparison::LessThanOrEqual(1)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_from_not_equal {
        use super::*;

        #[test]
        fn edge_count_from_not_equal_search_index_value_where_edge_count_from_not_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_from_not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountFrom(CountComparison::NotEqual(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_greater_than {
        use super::*;

        #[test]
        fn edge_count_to_greater_than_search_index_value_where_edge_count_to_greater_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to_greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(CountComparison::GreaterThan(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_greater_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_to_greater_than_or_equal_search_index_value_where_edge_count_to_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to_greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(
                                CountComparison::GreaterThanOrEqual(1)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_less_than {
        use super::*;

        #[test]
        fn edge_count_to_less_than_search_index_value_where_edge_count_to_less_than_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to_less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(CountComparison::LessThan(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_less_than_or_equal {
        use super::*;

        #[test]
        fn edge_count_to_less_than_or_equal_search_index_value_where_edge_count_to_less_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to_less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(
                                CountComparison::LessThanOrEqual(1)
                            )
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod edge_count_to_not_equal {
        use super::*;

        #[test]
        fn edge_count_to_not_equal_search_index_value_where_edge_count_to_not_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .edge_count_to_not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::EdgeCountTo(CountComparison::NotEqual(1))
                        }
                    ],
                    reverse: false
                })
            );
        }
    }
}

mod where_filter_key {
    use super::*;

    mod greater_than {
        use super::*;

        #[test]
        fn greater_than_search_index_value_where_key_greater_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::GreaterThan(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod greater_than_or_equal {
        use super::*;

        #[test]
        fn greater_than_or_equal_search_index_value_where_key_greater_than_or_equal_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::GreaterThanOrEqual(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod less_than {
        use super::*;

        #[test]
        fn less_than_search_index_value_where_key_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::LessThan(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod less_than_or_equal {
        use super::*;

        #[test]
        fn less_than_or_equal_search_index_value_where_key_less_than_or_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::LessThanOrEqual(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod not_equal {
        use super::*;

        #[test]
        fn not_equal_search_index_value_where_key_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::NotEqual(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod contains {
        use super::*;

        #[test]
        fn contains_search_index_value_where_key_contains_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .contains(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::Contains(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod starts_with {
        use super::*;

        #[test]
        fn starts_with_search_index_value_where_key_starts_with_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .starts_with(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::StartsWith(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod ends_with {
        use super::*;

        #[test]
        fn ends_with_search_index_value_where_key_ends_with_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .ends_with(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::EndsWith(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod any {
        use super::*;

        #[test]
        fn any_search_index_value_where_key_any_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .any(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::Any(DbValue::I64(1))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }

    mod regex {
        use super::*;

        #[test]
        fn regex_search_index_value_where_key_regex_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .key("k")
                        .regex("pattern")
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("k".to_string()),
                                value: Comparison::Regex(DbValue::String("pattern".to_string()))
                            })
                        }
                    ],
                    reverse: false
                })
            );
        }
    }
}

mod where_filter_logic_operator {
    use super::*;

    mod end_where {
        use super::*;

        #[test]
        fn end_where_search_index_value_where_node_and_where_key_value_or_key_value_end_where_should_build_query()
         {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .index("age")
                        .value(20)
                        .where_()
                        .node()
                        .and()
                        .where_()
                        .key("k")
                        .value(1)
                        .or()
                        .key("k")
                        .value(2)
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::Index,
                    origin: QueryId::Id(DbId(0)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::KeyValue(KeyValueComparison {
                                key: DbValue::String("age".to_string()),
                                value: Comparison::Equal(DbValue::I64(20))
                            })
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Equal(DbValue::I64(1))
                                    })
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::Or,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Equal(DbValue::I64(2))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }
    }
}

mod search_order_by {
    use super::*;

    mod offset {
        use super::*;

        #[test]
        fn offset_search_from_order_by_offset_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .order_by([DbKeyOrder::Desc("k".into())])
                        .offset(10)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 10,
                    order_by: vec![DbKeyOrder::Desc(DbValue::String("k".to_string()))],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }

    mod limit {
        use super::*;

        #[test]
        fn limit_search_from_order_by_limit_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .order_by([DbKeyOrder::Desc("k".into())])
                        .limit(5)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 0,
                    order_by: vec![DbKeyOrder::Desc(DbValue::String("k".to_string()))],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod select_offset {
    use super::*;

    mod limit {
        use super::*;

        #[test]
        fn limit_search_from_order_by_offset_limit_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .order_by([DbKeyOrder::Desc("k".into())])
                        .offset(10)
                        .limit(5)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 10,
                    order_by: vec![DbKeyOrder::Desc(DbValue::String("k".to_string()))],
                    conditions: vec![],
                    reverse: false
                })
            );
        }

        #[test]
        fn limit_search_from_offset_limit_should_build_query() {
            assert_eq!(
                QueryType::from(QueryBuilder::search().from(1).offset(10).limit(5).query()),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 5,
                    offset: 10,
                    order_by: vec![],
                    conditions: vec![],
                    reverse: false
                })
            );
        }
    }
}

mod where_key {
    use super::*;

    mod value {
        use super::*;

        #[test]
        fn value_search_from_where_key_value_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .value(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Equal(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn value_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .value(Comparison::Equal(1.into()))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Equal(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }

        #[test]
        fn value_regex_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .value(Comparison::Regex("^a".into()))
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Regex(DbValue::String("^a".to_string()))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod greater_than {
        use super::*;

        #[test]
        fn greater_than_search_from_where_key_greater_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .greater_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::GreaterThan(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod greater_than_or_equal {
        use super::*;

        #[test]
        fn greater_than_or_equal_search_from_where_key_greater_than_or_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .greater_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::GreaterThanOrEqual(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod less_than {
        use super::*;

        #[test]
        fn less_than_search_from_where_key_less_than_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .less_than(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::LessThan(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod less_than_or_equal {
        use super::*;

        #[test]
        fn less_than_or_equal_search_from_where_key_less_than_or_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .less_than_or_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::LessThanOrEqual(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod not_equal {
        use super::*;

        #[test]
        fn not_equal_search_from_where_key_not_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .not_equal(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::NotEqual(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod contains {
        use super::*;

        #[test]
        fn contains_search_from_where_key_contains_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .contains(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Contains(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod starts_with {
        use super::*;

        #[test]
        fn starts_with_search_from_where_key_starts_with_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .starts_with(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::StartsWith(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod ends_with {
        use super::*;

        #[test]
        fn ends_with_search_from_where_key_ends_with_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .ends_with(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::EndsWith(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod any {
        use super::*;

        #[test]
        fn any_search_from_where_key_any_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .any(1)
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Any(DbValue::I64(1))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }

    mod regex {
        use super::*;

        #[test]
        fn regex_search_from_where_key_regex_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("k")
                        .regex("pattern")
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![QueryCondition {
                        logic: QueryConditionLogic::And,
                        modifier: QueryConditionModifier::None,
                        data: QueryConditionData::KeyValue(KeyValueComparison {
                            key: DbValue::String("k".to_string()),
                            value: Comparison::Regex(DbValue::String("pattern".to_string()))
                        })
                    }],
                    reverse: false
                })
            );
        }
    }
}

mod where_logic_operator {
    use super::*;

    mod end_where {
        use super::*;

        #[test]
        fn end_where_equal_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(1)
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Equal(DbValue::I64(1))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn end_where_contains_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(Comparison::Contains(1.into()))
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Contains(DbValue::I64(1))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn end_where_contains_list_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(Comparison::Contains(([1, 2]).into()))
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Contains(DbValue::VecI64(vec![1, 2]))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn end_where_starts_with_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(Comparison::StartsWith(1.into()))
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::StartsWith(DbValue::I64(1))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn end_where_ends_with_list_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(Comparison::EndsWith(([1, 2]).into()))
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::EndsWith(DbValue::VecI64(vec![1, 2]))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }

        #[test]
        fn end_where_any_list_should_build_query() {
            assert_eq!(
                QueryType::from(
                    QueryBuilder::search()
                        .from(1)
                        .where_()
                        .node()
                        .or()
                        .where_()
                        .edge()
                        .and()
                        .key("k")
                        .value(Comparison::Any(([1, 2]).into()))
                        .end_where()
                        .query()
                ),
                QueryType::Search(SearchQuery {
                    algorithm: SearchQueryAlgorithm::BreadthFirst,
                    origin: QueryId::Id(DbId(1)),
                    destination: QueryId::Id(DbId(0)),
                    limit: 0,
                    offset: 0,
                    order_by: vec![],
                    conditions: vec![
                        QueryCondition {
                            logic: QueryConditionLogic::And,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Node
                        },
                        QueryCondition {
                            logic: QueryConditionLogic::Or,
                            modifier: QueryConditionModifier::None,
                            data: QueryConditionData::Where(vec![
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::Edge
                                },
                                QueryCondition {
                                    logic: QueryConditionLogic::And,
                                    modifier: QueryConditionModifier::None,
                                    data: QueryConditionData::KeyValue(KeyValueComparison {
                                        key: DbValue::String("k".to_string()),
                                        value: Comparison::Any(DbValue::VecI64(vec![1, 2]))
                                    })
                                }
                            ])
                        }
                    ],
                    reverse: false
                })
            );
        }
    }
}
