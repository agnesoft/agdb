pub mod insert;
pub mod insert_aliases;
pub mod insert_edge;
pub mod insert_index;
pub mod insert_nodes;
pub mod insert_values;
pub mod remove;
pub mod remove_aliases;
pub mod remove_ids;
pub mod remove_index;
pub mod remove_values;
pub mod search;
pub mod select;
pub mod select_aliases;
pub mod select_edge_count;
pub mod select_ids;
pub mod select_indexes;
pub mod select_key_count;
pub mod select_keys;
pub mod select_node_count;
pub mod select_values;
pub mod where_;
pub mod where_filter;

use self::insert::Insert;
use self::remove::Remove;
use self::search::Search;
use self::select::Select;
use crate::SearchQuery;

/// The starting point of all queries.
///
/// Options:
///
/// ```
/// use agdb::QueryBuilder;
///
/// QueryBuilder::insert();
/// QueryBuilder::remove();
/// QueryBuilder::search();
/// QueryBuilder::select();
/// ```
pub struct QueryBuilder;

impl QueryBuilder {
    /// Allows inserting data into the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::{DbId, QueryBuilder, DbType};
    ///
    /// #[derive(DbType)]
    /// struct MyValue { db_id: Option<DbId>, key: String }
    ///
    /// QueryBuilder::insert().nodes();
    /// QueryBuilder::insert().edges();
    /// QueryBuilder::insert().aliases("a");
    /// QueryBuilder::insert().aliases(["a", "b"]);
    /// QueryBuilder::insert().element(&MyValue { db_id: Some(DbId(1)), key: "a".to_string(), });
    /// QueryBuilder::insert().elements(&[MyValue { db_id: Some(DbId(1)), key: "a".to_string(), }]);
    /// QueryBuilder::insert().index("k");
    /// QueryBuilder::insert().values([[("k", 1).into()]]);
    /// QueryBuilder::insert().values_uniform([("k", 1).into()]);
    /// ```
    pub fn insert() -> Insert {
        Insert {}
    }

    /// Allows removing data from the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::remove().ids(1);
    /// QueryBuilder::remove().ids([1, 2]);
    /// QueryBuilder::remove().ids(QueryBuilder::search().from(1).query());
    /// QueryBuilder::remove().index("k");
    /// QueryBuilder::remove().aliases("a");
    /// QueryBuilder::remove().aliases(["a", "b"]);
    /// QueryBuilder::remove().values("k");
    /// ```
    pub fn remove() -> Remove {
        Remove {}
    }

    /// Search the database by traversing the graph
    /// and returns element ids using breadth first,
    /// depth first or A* algorithm:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    ///
    /// QueryBuilder::search().from(1); // BFS
    /// QueryBuilder::search().to(1); // BFS
    /// QueryBuilder::search().breadth_first();
    /// QueryBuilder::search().depth_first();
    /// QueryBuilder::search().elements();
    /// ```
    pub fn search() -> Search<SearchQuery> {
        Search(SearchQuery::new())
    }

    /// Selects data from the database:
    ///
    /// Options:
    ///
    /// ```
    /// use agdb::QueryBuilder;
    /// use agdb::DbType;
    /// use agdb::DbId;
    ///
    /// #[derive(DbType)]
    /// struct MyValue { db_id: Option<DbId>, key: String }
    ///
    /// QueryBuilder::select().ids(1);
    /// QueryBuilder::select().ids([1, 2]);
    /// QueryBuilder::select().ids(QueryBuilder::search().from(1).query());
    /// QueryBuilder::select().aliases();
    /// QueryBuilder::select().elements::<MyValue>();
    /// QueryBuilder::select().keys();
    /// QueryBuilder::select().key_count();
    /// QueryBuilder::select().node_count();
    /// QueryBuilder::select().values("k");
    /// ```
    pub fn select() -> Select {
        Select {}
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use crate::Db;
    use crate::DbElement;
    use crate::DbError;
    use crate::DbErrorCategory;
    use crate::DbErrorType;
    use crate::DbFile;
    use crate::DbImpl;
    use crate::DbKeyValue;
    use crate::DbMemory;
    use crate::DbType;
    use crate::DbValue;
    use crate::Query;
    use crate::QueryBuilder;
    use crate::QueryId;
    use crate::QueryMut;
    use crate::QueryResult;
    use crate::StorageData;
    use crate::test_utilities::test_file::TestFile;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    #[derive(Clone, Debug, PartialEq)]
    pub(crate) struct Elem {
        pub(crate) id: Option<i64>,
        pub(crate) k: i64,
    }

    impl DbType for Elem {
        type ValueType = Elem;

        fn db_id(&self) -> Option<QueryId> {
            self.id.map(QueryId::from)
        }

        fn db_keys() -> Vec<DbValue> {
            vec!["k".into()]
        }

        fn from_db_element(element: &DbElement) -> Result<Self::ValueType, DbError> {
            Ok(Elem {
                id: Some(element.id.0),
                k: element.values[0].value.to_i64()?,
            })
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![("k", self.k).into()]
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    pub(crate) struct Tagged;

    impl DbType for Tagged {
        type ValueType = Tagged;

        fn db_id(&self) -> Option<QueryId> {
            None
        }

        fn db_keys() -> Vec<DbValue> {
            vec!["t1".into(), "t2".into()]
        }

        fn from_db_element(_element: &DbElement) -> Result<Self::ValueType, DbError> {
            Ok(Tagged)
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![("t1", 1).into(), ("t2", 2).into()]
        }

        fn db_element_id() -> Option<DbValue> {
            Some("tagged".into())
        }
    }

    thread_local! {
        static SWITCHED_ID: std::cell::RefCell<Option<DbValue>> = const { std::cell::RefCell::new(None) };
    }

    /// Type whose `db_element_id` is chosen at runtime so that one
    /// monomorphization can exercise both branches of generic code.
    #[derive(Clone, Debug, PartialEq)]
    pub(crate) struct Switched;

    impl Switched {
        pub(crate) fn set_element_id(id: Option<&str>) {
            SWITCHED_ID.with(|v| *v.borrow_mut() = id.map(DbValue::from));
        }
    }

    impl DbType for Switched {
        type ValueType = Switched;

        fn db_id(&self) -> Option<QueryId> {
            None
        }

        fn db_keys() -> Vec<DbValue> {
            vec!["k".into()]
        }

        fn from_db_element(_element: &DbElement) -> Result<Self::ValueType, DbError> {
            Ok(Switched)
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![]
        }

        fn db_element_id() -> Option<DbValue> {
            SWITCHED_ID.with(|v| v.borrow().clone())
        }
    }

    pub(crate) type Outcome = Result<QueryResult, (DbErrorCategory, DbErrorType, String)>;

    static FILES: AtomicUsize = AtomicUsize::new(0);

    fn outcome(result: Result<QueryResult, DbError>) -> Outcome {
        result.map_err(|e| (e.category, e.ty, e.description))
    }

    fn file() -> TestFile {
        TestFile::from(format!(
            "./query_builder.{}.testfile",
            FILES.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// Nodes `1` ("a", k=1), `2` ("b", k=2, l="x"), `3` ("c") and edges
    /// `-1` (1 -> 2, w=1), `-2` (2 -> 3, w=2), `-3` (1 -> 3).
    fn populate<Store: StorageData>(db: &DbImpl<Store>) {
        db.exec_mut(
            QueryBuilder::insert()
                .nodes()
                .aliases(["a", "b", "c"])
                .values([
                    vec![("k", 1).into()],
                    vec![("k", 2).into(), ("l", "x").into()],
                    vec![],
                ])
                .query(),
        )
        .unwrap();
        db.exec_mut(
            QueryBuilder::insert()
                .edges()
                .from(["a", "b", "a"])
                .to(["b", "c", "c"])
                .values([vec![("w", 1).into()], vec![("w", 2).into()], vec![]])
                .query(),
        )
        .unwrap();
    }

    /// Runs the read `query` on the graph in every storage kind and
    /// returns the outcome after checking it is the same in all of them.
    pub(crate) fn exec_on_every_storage<Q: Query + Clone>(query: &Q) -> Outcome {
        let mapped_file = file();
        let plain_file = file();
        let memory = DbMemory::new("query_builder_memory").unwrap();
        let mapped = Db::new(mapped_file.file_name()).unwrap();
        let plain = DbFile::new(plain_file.file_name()).unwrap();
        populate(&memory);
        populate(&mapped);
        populate(&plain);

        let expected = outcome(memory.exec(query.clone()));

        assert_eq!(outcome(mapped.exec(query.clone())), expected);
        assert_eq!(outcome(plain.exec(query.clone())), expected);
        expected
    }

    /// Runs the write `query` on the graph in every storage kind and returns the outcome
    /// together with the contents of the database afterwards, both checked to be the same
    /// in all of them.
    pub(crate) fn exec_mut_on_every_storage<Q: QueryMut + Clone>(
        query: &Q,
    ) -> (Outcome, Vec<Outcome>) {
        fn after<Store: StorageData>(db: &DbImpl<Store>) -> Vec<Outcome> {
            vec![
                outcome(
                    db.exec(
                        QueryBuilder::select()
                            .ids(QueryBuilder::search().elements().query())
                            .query(),
                    ),
                ),
                outcome(db.exec(QueryBuilder::select().aliases().query())),
                outcome(db.exec(QueryBuilder::select().indexes().query())),
            ]
        }

        let mapped_file = file();
        let plain_file = file();
        let memory = DbMemory::new("query_builder_memory").unwrap();
        let mapped = Db::new(mapped_file.file_name()).unwrap();
        let plain = DbFile::new(plain_file.file_name()).unwrap();
        populate(&memory);
        populate(&mapped);
        populate(&plain);

        let expected = outcome(memory.exec_mut(query.clone()));
        let expected_after = after(&memory);

        assert_eq!(outcome(mapped.exec_mut(query.clone())), expected);
        assert_eq!(after(&mapped), expected_after);
        assert_eq!(outcome(plain.exec_mut(query.clone())), expected);
        assert_eq!(after(&plain), expected_after);
        (expected, expected_after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryIds;
    use crate::query_builder::test_helpers::*;

    mod query_builder {
        use super::*;

        mod insert {
            use super::*;

            #[test]
            fn insert_should_round_trip_the_test_helper_types() {
                use crate::DbType;
                let db = crate::DbMemory::new("query_builder_helpers").unwrap();
                Switched::set_element_id(Some("x"));

                let tagged: Vec<Tagged> = db
                    .exec_mut(QueryBuilder::insert().element(&Tagged).query())
                    .unwrap()
                    .try_into()
                    .unwrap();
                let switched: Vec<Switched> = db
                    .exec_mut(QueryBuilder::insert().element(&Switched).query())
                    .unwrap()
                    .try_into()
                    .unwrap();

                assert_eq!(tagged, vec![Tagged]);
                assert_eq!(switched, vec![Switched]);
                assert_eq!(Switched::db_element_id(), Some("x".into()));
            }

            #[test]
            fn insert_should_start_an_insert_query() {
                let query = QueryBuilder::insert().index("k").query();

                assert_eq!(query, crate::InsertIndexQuery("k".into()));
            }

            #[test]
            fn insert_should_execute_the_same_on_every_storage() {
                let query = QueryBuilder::insert().nodes().count(2).query();

                let (outcome, after) = exec_mut_on_every_storage(&query);

                assert_eq!(outcome.unwrap().result, 2);
                assert!(after.iter().all(|r| r.is_ok()));
            }
        }

        mod remove {
            use super::*;

            #[test]
            fn remove_should_start_a_remove_query() {
                let query = QueryBuilder::remove().ids(1).query();

                assert_eq!(query, crate::RemoveQuery(QueryIds::Ids(vec![1.into()])));
            }
        }

        mod search {
            use super::*;

            fn complex_search() -> crate::SearchQuery {
                QueryBuilder::search()
                    .from("a")
                    .limit(3)
                    .where_()
                    .not()
                    .where_()
                    .keys(["k", "l"])
                    .or()
                    .key("k")
                    .regex("x")
                    .end_where()
                    .and()
                    .edge_count_from_less_than(5)
                    .query()
            }

            #[cfg(feature = "serde")]
            #[test]
            fn search_builder_output_should_round_trip_through_serde() {
                use crate::query::test_helpers::serde_round_trip;

                serde_round_trip(&complex_search());
                serde_round_trip(&QueryBuilder::select().values("k").search().from(1).query());
                serde_round_trip(
                    &QueryBuilder::remove()
                        .search()
                        .from(1)
                        .where_()
                        .node()
                        .query(),
                );
            }

            #[cfg(feature = "derive")]
            #[test]
            fn search_builder_output_should_round_trip_through_agdb_serialize() {
                use crate::query::test_helpers::agdb_round_trip;

                agdb_round_trip(&complex_search());
                agdb_round_trip(&QueryBuilder::select().values("k").search().from(1).query());
                agdb_round_trip(
                    &QueryBuilder::remove()
                        .search()
                        .from(1)
                        .where_()
                        .node()
                        .query(),
                );
            }

            #[test]
            fn search_builder_output_should_match_the_struct_built_query() {
                use crate::query::query_condition::{
                    Comparison, CountComparison, KeyValueComparison, QueryCondition,
                    QueryConditionData, QueryConditionLogic, QueryConditionModifier,
                };

                let condition = |logic, modifier, data| QueryCondition {
                    logic,
                    modifier,
                    data,
                };
                let expected = crate::SearchQuery {
                    origin: "a".into(),
                    limit: 3,
                    conditions: vec![
                        condition(
                            QueryConditionLogic::And,
                            QueryConditionModifier::Not,
                            QueryConditionData::Where(vec![
                                condition(
                                    QueryConditionLogic::And,
                                    QueryConditionModifier::None,
                                    QueryConditionData::Keys(vec!["k".into(), "l".into()]),
                                ),
                                condition(
                                    QueryConditionLogic::Or,
                                    QueryConditionModifier::None,
                                    QueryConditionData::KeyValue(KeyValueComparison {
                                        key: "k".into(),
                                        value: Comparison::Regex("x".into()),
                                    }),
                                ),
                            ]),
                        ),
                        condition(
                            QueryConditionLogic::And,
                            QueryConditionModifier::None,
                            QueryConditionData::EdgeCountFrom(CountComparison::LessThan(5)),
                        ),
                    ],
                    ..crate::SearchQuery::new()
                };

                assert_eq!(complex_search(), expected);
            }

            #[test]
            fn search_should_start_with_the_default_search_query() {
                assert_eq!(QueryBuilder::search().0, SearchQuery::new());
            }

            #[test]
            fn search_should_execute_the_same_on_every_storage() {
                let query = QueryBuilder::search().from("a").query();

                let outcome = exec_on_every_storage(&query);

                assert_eq!(outcome.unwrap().ids().len(), 6);
            }
        }

        mod select {
            use super::*;

            #[test]
            fn select_should_start_a_select_query() {
                let query = QueryBuilder::select().node_count().query();

                assert_eq!(query, crate::SelectNodeCountQuery {});
                assert_eq!(exec_on_every_storage(&query).unwrap().result, 3);
            }
        }
    }
}
