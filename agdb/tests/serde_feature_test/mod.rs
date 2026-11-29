use agdb::DbElement;
use agdb::DbId;
use agdb::DbKeyOrder;
use agdb::DbValue;
use agdb::InsertNodesQuery;
use agdb::QueryBuilder;
use agdb::QueryResult;
use agdb::QueryType;
use agdb::SelectValuesQuery;

use crate::test_db::TestDb;

mod query_result {
    use super::*;

    #[test]
    fn query_result_should_roundtrip_through_json() {
        let insert_query_json = serde_json::to_string(
            &QueryBuilder::insert()
                .nodes()
                .values([[("key", 10).into()]])
                .query(),
        )
        .unwrap();
        let select_query_json =
            serde_json::to_string(&QueryBuilder::select().ids(1).query()).unwrap();

        let db = TestDb::new();
        let insert_query: InsertNodesQuery = serde_json::from_str(&insert_query_json).unwrap();
        let select_query: SelectValuesQuery = serde_json::from_str(&select_query_json).unwrap();

        db.exec_mut(insert_query, 1);
        let result = db.exec_result(select_query);

        let result_string = serde_json::to_string(&result).unwrap();
        let result_back: QueryResult = serde_json::from_str(&result_string).unwrap();

        assert_eq!(result_back.result, 1);
        assert_eq!(
            result_back.elements,
            vec![DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("key", 10).into()]
            }]
        );
    }

    #[test]
    fn query_result_vec_db_value_should_roundtrip_through_json() {
        let items = DbValue::VecDbValue(vec![
            DbValue::I64(42),
            DbValue::String("hello".to_string()),
            DbValue::Bytes(vec![1, 2, 3]),
            DbValue::U64(99),
        ]);

        let db = TestDb::new();
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .values([[("items", items.clone()).into()]])
                .query(),
            1,
        );

        let result = db.exec_result(QueryBuilder::select().ids(1).query());
        let result_json = serde_json::to_string(&result).unwrap();
        let result_back: QueryResult = serde_json::from_str(&result_json).unwrap();

        assert_eq!(result_back.result, 1);
        assert_eq!(
            result_back.elements,
            vec![DbElement {
                id: DbId(1),
                from: DbId::default(),
                to: DbId::default(),
                values: vec![("items", items).into()]
            }]
        );
    }
}

mod query_type {
    use super::*;

    #[test]
    fn query_type_should_roundtrip_every_query_through_json() {
        let queries: Vec<QueryType> = vec![
            QueryBuilder::insert().aliases("").ids(1).query().into(),
            QueryBuilder::insert().edges().from(1).to(1).query().into(),
            QueryBuilder::insert().index("").query().into(),
            QueryBuilder::insert().nodes().count(1).query().into(),
            QueryBuilder::insert()
                .values([[("k", 1).into()]])
                .ids(1)
                .query()
                .into(),
            QueryBuilder::remove().ids(1).query().into(),
            QueryBuilder::remove().aliases("").query().into(),
            QueryBuilder::remove().index("").query().into(),
            QueryBuilder::remove()
                .values(Vec::<u64>::new())
                .ids(1)
                .query()
                .into(),
            QueryBuilder::search().from(1).query().into(),
            QueryBuilder::select().ids(1).query().into(),
            QueryBuilder::select().aliases().ids(1).query().into(),
            QueryBuilder::select().aliases().query().into(),
            QueryBuilder::select().edge_count().ids(1).query().into(),
            QueryBuilder::select().keys().ids(1).query().into(),
            QueryBuilder::select().key_count().ids(1).query().into(),
            QueryBuilder::select().node_count().query().into(),
            QueryBuilder::select()
                .values(Vec::<u64>::new())
                .ids(1)
                .query()
                .into(),
            QueryBuilder::select().indexes().query().into(),
        ];

        let as_str = serde_json::to_string(&queries).unwrap();
        let back: Vec<QueryType> = serde_json::from_str(&as_str).unwrap();

        assert_eq!(queries, back);
    }

    #[test]
    fn query_type_search_conditions_should_roundtrip_through_json() {
        let query = QueryType::Search(
            QueryBuilder::search()
                .depth_first()
                .from(1)
                .to(2)
                .order_by([DbKeyOrder::Asc("key".into())])
                .offset(10)
                .limit(10)
                .where_()
                .distance(agdb::CountComparison::LessThan(10))
                .and()
                .where_()
                .keys("key")
                .or()
                .key("key")
                .value(1.1)
                .end_where()
                .and()
                .edge_count(agdb::CountComparison::GreaterThan(1))
                .and()
                .not_beyond()
                .ids("alias")
                .and()
                .where_()
                .edge()
                .or()
                .node()
                .end_where()
                .and()
                .not()
                .edge_count_from(agdb::CountComparison::LessThan(1))
                .and()
                .not()
                .edge_count_to(agdb::CountComparison::GreaterThan(5))
                .and()
                .beyond()
                .key("key")
                .value(agdb::Comparison::Contains("something".into()))
                .query(),
        );

        let as_str = serde_json::to_string(&query).unwrap();
        let back: QueryType = serde_json::from_str(&as_str).unwrap();

        assert_eq!(query, back);
    }
}

mod db_value {
    use super::*;

    #[test]
    fn db_value_every_variant_should_roundtrip_through_json() {
        let values = vec![
            DbValue::Bytes(vec![]),
            DbValue::Bytes(vec![0, 255]),
            DbValue::I64(i64::MIN),
            DbValue::I64(i64::MAX),
            DbValue::U64(u64::MAX),
            DbValue::F64(1.5.into()),
            DbValue::F64((-0.25).into()),
            DbValue::String(String::new()),
            DbValue::String("a \"quoted\" \u{1F600} string".to_string()),
            DbValue::VecI64(vec![]),
            DbValue::VecI64(vec![-1, 0, 1]),
            DbValue::VecU64(vec![0, u64::MAX]),
            DbValue::VecF64(vec![0.5.into(), 2.5.into()]),
            DbValue::VecString(vec!["a".to_string(), String::new()]),
            DbValue::VecDbValue(vec![
                DbValue::I64(1),
                DbValue::VecString(vec!["x".to_string()]),
            ]),
            DbValue::None,
        ];

        for value in values {
            let json = serde_json::to_string(&value).unwrap();
            let back: DbValue = serde_json::from_str(&json).unwrap();

            assert_eq!(back, value, "json: {json}");
        }
    }
}
