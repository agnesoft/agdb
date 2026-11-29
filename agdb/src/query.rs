pub mod amend;
pub(crate) mod faulty_storage;
pub mod insert_aliases_query;
pub mod insert_edges_query;
pub mod insert_index_query;
pub mod insert_nodes_query;
pub mod insert_values_query;
pub mod query_aliases;
pub mod query_condition;
pub mod query_id;
pub mod query_ids;
pub mod query_result;
pub mod query_values;
pub mod remove_aliases_query;
pub mod remove_index_query;
pub mod remove_query;
pub mod remove_values_query;
pub mod search_query;
pub mod select_aliases_query;
pub mod select_all_aliases_query;
pub mod select_all_edge_count_query;
pub mod select_edge_count_query;
pub mod select_indexes_query;
pub mod select_key_count_query;
pub mod select_keys_query;
pub mod select_node_count;
pub mod select_values_query;

use crate::DbError;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;
use crate::TransactionMut;

/// Trait for immutable `agdb` database queries. This
/// trait is unlikely to be implementable for user types.
pub trait Query {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError>;
}

/// Trait for mutable `agdb` database queries. This
/// trait is unlikely to be implementable for user types.
pub trait QueryMut {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError>;
}

#[cfg(any(feature = "serde", feature = "openapi"))]
use crate::{
    InsertAliasesQuery, InsertEdgesQuery, InsertIndexQuery, InsertNodesQuery, InsertValuesQuery,
    RemoveAliasesQuery, RemoveIndexQuery, RemoveQuery, RemoveValuesQuery, SearchQuery,
    SelectAliasesQuery, SelectAllAliasesQuery, SelectAllEdgeCountQuery, SelectEdgeCountQuery,
    SelectIndexesQuery, SelectKeyCountQuery, SelectKeysQuery, SelectNodeCountQuery,
    SelectValuesQuery,
};

/// Convenience enum for serializing/deserializing queries.
#[cfg(any(feature = "serde", feature = "openapi"))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
#[expect(clippy::large_enum_variant)]
pub enum QueryType {
    InsertAlias(InsertAliasesQuery),
    InsertEdges(InsertEdgesQuery),
    InsertIndex(InsertIndexQuery),
    InsertNodes(InsertNodesQuery),
    InsertValues(InsertValuesQuery),
    Remove(RemoveQuery),
    RemoveAliases(RemoveAliasesQuery),
    RemoveIndex(RemoveIndexQuery),
    RemoveValues(RemoveValuesQuery),
    Search(SearchQuery),
    SelectAliases(SelectAliasesQuery),
    SelectAllAliases(SelectAllAliasesQuery),
    SelectEdgeCount(SelectEdgeCountQuery),
    SelectIndexes(SelectIndexesQuery),
    SelectKeys(SelectKeysQuery),
    SelectKeyCount(SelectKeyCountQuery),
    SelectNodeCount(SelectNodeCountQuery),
    SelectValues(SelectValuesQuery),
    // Appended: the cluster log serializes the variants by position.
    SelectAllEdgeCount(SelectAllEdgeCountQuery),
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<InsertAliasesQuery> for QueryType {
    fn from(value: InsertAliasesQuery) -> Self {
        QueryType::InsertAlias(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<InsertIndexQuery> for QueryType {
    fn from(value: InsertIndexQuery) -> Self {
        QueryType::InsertIndex(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<InsertEdgesQuery> for QueryType {
    fn from(value: InsertEdgesQuery) -> Self {
        QueryType::InsertEdges(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<InsertNodesQuery> for QueryType {
    fn from(value: InsertNodesQuery) -> Self {
        QueryType::InsertNodes(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<InsertValuesQuery> for QueryType {
    fn from(value: InsertValuesQuery) -> Self {
        QueryType::InsertValues(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<RemoveQuery> for QueryType {
    fn from(value: RemoveQuery) -> Self {
        QueryType::Remove(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<RemoveAliasesQuery> for QueryType {
    fn from(value: RemoveAliasesQuery) -> Self {
        QueryType::RemoveAliases(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<RemoveIndexQuery> for QueryType {
    fn from(value: RemoveIndexQuery) -> Self {
        QueryType::RemoveIndex(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<RemoveValuesQuery> for QueryType {
    fn from(value: RemoveValuesQuery) -> Self {
        QueryType::RemoveValues(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SearchQuery> for QueryType {
    fn from(value: SearchQuery) -> Self {
        QueryType::Search(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectAliasesQuery> for QueryType {
    fn from(value: SelectAliasesQuery) -> Self {
        QueryType::SelectAliases(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectAllAliasesQuery> for QueryType {
    fn from(value: SelectAllAliasesQuery) -> Self {
        QueryType::SelectAllAliases(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectAllEdgeCountQuery> for QueryType {
    fn from(value: SelectAllEdgeCountQuery) -> Self {
        QueryType::SelectAllEdgeCount(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectEdgeCountQuery> for QueryType {
    fn from(value: SelectEdgeCountQuery) -> Self {
        QueryType::SelectEdgeCount(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectIndexesQuery> for QueryType {
    fn from(value: SelectIndexesQuery) -> Self {
        QueryType::SelectIndexes(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectKeyCountQuery> for QueryType {
    fn from(value: SelectKeyCountQuery) -> Self {
        QueryType::SelectKeyCount(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectKeysQuery> for QueryType {
    fn from(value: SelectKeysQuery) -> Self {
        QueryType::SelectKeys(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectNodeCountQuery> for QueryType {
    fn from(value: SelectNodeCountQuery) -> Self {
        QueryType::SelectNodeCount(value)
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
impl From<SelectValuesQuery> for QueryType {
    fn from(value: SelectValuesQuery) -> Self {
        QueryType::SelectValues(value)
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use crate::DbError;
    use crate::DbErrorType;
    use crate::DbImpl;
    use crate::QueryBuilder;
    use crate::QueryResult;
    use crate::query::faulty_storage::FaultyStorage;
    use crate::query::faulty_storage::fail_reads_after;
    use crate::query::faulty_storage::set_overlay_limit;
    use crate::storage::DEFAULT_OVERLAY_LIMIT;
    use std::fmt::Debug;

    pub(crate) type TestDb = DbImpl<FaultyStorage>;

    /// Runs `operation` failing its 0th, 1st, 2nd... storage read until it
    /// succeeds. Every failed run must report an error and leave the database
    /// as it was and the final run must give the `expected` result.
    pub(crate) fn assert_survives_read_faults<T: Debug + PartialEq>(
        db: &TestDb,
        expected: &T,
        operation: impl Fn(&TestDb) -> Result<T, DbError>,
    ) {
        let before = snapshot(db);
        let mut reads = 0;

        loop {
            fail_reads_after(reads);
            let result = operation(db);
            fail_reads_after(u64::MAX);

            match result {
                Ok(value) => {
                    assert_eq!(&value, expected, "reads: {reads}");
                    return;
                }
                Err(error) => {
                    assert_eq!(error.description, "injected read failure", "reads: {reads}");
                    assert_eq!(snapshot(db), before, "reads: {reads}");
                    reads += 1;
                }
            }
        }
    }

    /// WHY: with no overlay the writes reach the storage so that the reads of
    /// the element just written can fail too. Nothing is restored after that
    /// so every failure gets a new database.
    fn assert_spilling_fails_on_every_read<Q: crate::QueryMut + Clone>(query: Q) {
        let mut reads = 0;

        loop {
            let db = graph();
            set_overlay_limit(0);
            fail_reads_after(reads);
            let result = db.exec_mut(query.clone());
            fail_reads_after(u64::MAX);
            set_overlay_limit(DEFAULT_OVERLAY_LIMIT);

            if result.is_ok() {
                return;
            }

            reads += 1;
        }
    }

    /// Nodes `1` ("a", k=1), `2` ("b", k=2, l="x"), `3` ("c") and edges
    /// `-1` (1 -> 2, w=1), `-2` (2 -> 3, w=2), `-3` (1 -> 3).
    pub(crate) fn graph() -> TestDb {
        let db = TestDb::new("query_test_graph").unwrap();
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
        db
    }

    pub(crate) fn snapshot(db: &TestDb) -> Vec<QueryResult> {
        vec![
            db.exec(
                QueryBuilder::select()
                    .ids(QueryBuilder::search().elements().query())
                    .query(),
            )
            .unwrap(),
            db.exec(QueryBuilder::select().aliases().query()).unwrap(),
            db.exec(QueryBuilder::select().indexes().query()).unwrap(),
            db.exec(QueryBuilder::select().node_count().query())
                .unwrap(),
            db.exec(QueryBuilder::select().edge_count().query())
                .unwrap(),
        ]
    }

    /// Runs the `query` in a transaction that is then rolled back and checks
    /// that the database is exactly as it was and the query worked in it.
    pub(crate) fn assert_rolls_back<Q: crate::QueryMut>(db: &TestDb, query: Q) {
        let before = snapshot(db);
        let rolled_back = db.transaction_mut(|t| {
            t.exec_mut(query).unwrap();
            Err::<(), DbError>(DbError::query(DbErrorType::NotAllowed, "rollback"))
        });

        assert_eq!(rolled_back.unwrap_err().description, "rollback");
        assert_eq!(snapshot(db), before);
    }

    /// Checks that the failing `query` returns the error and leaves no trace.
    pub(crate) fn assert_fails_cleanly<Q: crate::QueryMut>(
        db: &TestDb,
        query: Q,
        ty: DbErrorType,
    ) -> DbError {
        let before = snapshot(db);
        let error = db.exec_mut(query).unwrap_err();

        assert_eq!(error.ty, ty);
        assert_eq!(snapshot(db), before);
        error
    }

    pub(crate) fn assert_exec_mut_survives_read_faults<Q: crate::QueryMut + Clone>(query: Q) {
        let expected = graph().exec_mut(query.clone()).unwrap();

        assert_survives_read_faults(&graph(), &expected, |db| db.exec_mut(query.clone()));
        assert_spilling_fails_on_every_read(query);
    }

    pub(crate) fn assert_exec_survives_read_faults<Q: crate::Query + Clone>(query: Q) {
        let db = graph();
        let expected = db.exec(query.clone()).unwrap();

        assert_survives_read_faults(&db, &expected, |db| db.exec(query.clone()));
    }

    pub(crate) fn ids(result: &QueryResult) -> Vec<i64> {
        result.elements.iter().map(|e| e.id.0).collect()
    }

    pub(crate) fn derives<T: Clone + Debug + PartialEq>(value: T, other: T) {
        assert_eq!(value.clone(), value);
        assert_ne!(value, other);
        assert!(!format!("{value:?}").is_empty());
    }

    #[cfg(feature = "derive")]
    pub(crate) fn agdb_round_trip<T: crate::AgdbSerialize + Debug + PartialEq>(value: &T) {
        let bytes = value.serialize();

        assert_eq!(bytes.len() as u64, value.serialized_size());
        assert_eq!(&T::deserialize(&bytes).unwrap(), value);

        for len in 0..bytes.len() {
            assert!(T::deserialize(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    #[cfg(feature = "serde")]
    pub(crate) fn serde_round_trip<T>(value: &T) -> String
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Debug + PartialEq,
    {
        let json = serde_json::to_string(value).unwrap();

        assert_eq!(&serde_json::from_str::<T>(&json).unwrap(), value);
        json
    }
}

#[cfg(any(feature = "serde", feature = "openapi"))]
#[cfg(test)]
mod tests {
    use super::test_helpers::*;
    use super::*;
    #[cfg(feature = "derive")]
    use crate::AgdbSerialize;
    use crate::Db;
    use crate::DbError;
    use crate::DbErrorCategory;
    use crate::DbErrorType;
    use crate::DbFile;
    use crate::DbImpl;
    use crate::DbKeyOrder;
    use crate::DbMemory;
    use crate::QueryBuilder;
    use crate::QueryIds;
    use crate::test_utilities::test_file::TestFile;

    fn every_query() -> Vec<QueryType> {
        vec![
            QueryBuilder::insert().nodes().count(2).query().into(),
            QueryBuilder::insert()
                .aliases(["node1", "node2"])
                .ids([1, 2])
                .query()
                .into(),
            QueryBuilder::insert()
                .edges()
                .from("node1")
                .to("node2")
                .query()
                .into(),
            QueryBuilder::insert()
                .values([[("key", 1.1).into()]])
                .ids("node1")
                .query()
                .into(),
            QueryBuilder::insert().index("key").query().into(),
            QueryBuilder::search().from(1).query().into(),
            QueryBuilder::select().ids(1).query().into(),
            QueryBuilder::select().aliases().ids(1).query().into(),
            QueryBuilder::select().aliases().query().into(),
            QueryBuilder::select().indexes().query().into(),
            QueryBuilder::select().keys().ids(1).query().into(),
            QueryBuilder::select().key_count().ids(1).query().into(),
            QueryBuilder::select().edge_count().ids(1).query().into(),
            QueryBuilder::select().edge_count().query().into(),
            QueryBuilder::select().node_count().query().into(),
            QueryBuilder::select().values("key").ids(1).query().into(),
            QueryBuilder::remove().aliases("node2").query().into(),
            QueryBuilder::remove().index("key").query().into(),
            QueryBuilder::remove().values("key").ids(1).query().into(),
            QueryBuilder::remove().ids("node1").query().into(),
            QueryBuilder::search()
                .depth_first()
                .to(1)
                .order_by(DbKeyOrder::Asc("id".into()))
                .offset(10)
                .limit(10)
                .where_()
                .node()
                .or()
                .edge()
                .and()
                .not_beyond()
                .keys("hidden")
                .and()
                .where_()
                .distance(2)
                .or()
                .key("key")
                .value(crate::Comparison::NotEqual("value".into()))
                .query()
                .into(),
        ]
    }

    mod query_type {
        use super::*;

        #[test]
        fn query_type_should_clone_compare_and_debug_print_every_variant() {
            let queries = every_query();

            for (index, query) in queries.iter().enumerate() {
                assert_eq!(&query.clone(), query, "query: {index}");
                assert!(!format!("{query:?}").is_empty(), "query: {index}");
            }

            assert_ne!(queries[0], queries[1]);
            assert_ne!(
                queries[0],
                QueryBuilder::insert().nodes().count(3).query().into()
            );
        }

        #[test]
        fn query_type_should_have_a_variant_per_query() {
            let queries = every_query();
            let names = queries
                .iter()
                .map(|q| format!("{q:?}"))
                .map(|q| q.split('(').next().unwrap().to_string())
                .collect::<Vec<_>>();

            assert_eq!(names.len(), 21);
            for name in [
                "InsertAlias",
                "InsertEdges",
                "InsertIndex",
                "InsertNodes",
                "InsertValues",
                "Remove",
                "RemoveAliases",
                "RemoveIndex",
                "RemoveValues",
                "Search",
                "SelectAliases",
                "SelectAllAliases",
                "SelectEdgeCount",
                "SelectIndexes",
                "SelectKeys",
                "SelectKeyCount",
                "SelectNodeCount",
                "SelectValues",
                "SelectAllEdgeCount",
            ] {
                assert!(names.iter().any(|n| n == name), "variant: {name}");
            }
        }

        #[cfg(feature = "derive")]
        #[test]
        fn query_type_should_round_trip_through_agdb_serialize() {
            for (index, query) in every_query().iter().enumerate() {
                agdb_round_trip(query);
                assert!(
                    <QueryType as AgdbSerialize>::deserialize(&query.serialize()).is_ok(),
                    "query: {index}"
                );
            }

            agdb_round_trip(&every_query());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn query_type_select_all_edge_count_should_be_the_last_serialized_variant() {
            let query: QueryType = QueryBuilder::select().edge_count().query().into();
            let last: QueryType = SelectAllEdgeCountQuery {}.into();

            assert_eq!(query, last);
            assert_eq!(last.serialize()[0], 18);
        }

        #[cfg(feature = "derive")]
        #[test]
        fn query_type_deserialize_truncated_should_not_panic() {
            for query in every_query() {
                let bytes = query.serialize();

                for len in 0..bytes.len() {
                    let _ = QueryType::deserialize(&bytes[..len]);
                }
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_type_should_round_trip_through_serde() {
            for query in every_query() {
                serde_round_trip(&query);
            }

            serde_round_trip(&every_query());
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_type_should_serialize_as_externally_tagged_json() {
            let json = serde_round_trip(&QueryType::SelectAllEdgeCount(SelectAllEdgeCountQuery {}));

            assert_eq!(json, r#"{"SelectAllEdgeCount":{}}"#);
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_type_unknown_variant_should_fail_to_deserialize() {
            assert!(serde_json::from_str::<QueryType>(r#"{"Unknown":{}}"#).is_err());
            assert!(serde_json::from_str::<QueryType>("{}").is_err());
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_should_wrap_each_query_in_its_variant() {
                    assert!(matches!(
                        QueryType::from(InsertAliasesQuery {
                            ids: QueryIds::Ids(vec![]),
                            aliases: vec![]
                        }),
                        QueryType::InsertAlias(_)
                    ));
                    assert!(matches!(
                        QueryType::from(InsertIndexQuery("k".into())),
                        QueryType::InsertIndex(_)
                    ));
                    assert!(matches!(
                        QueryType::from(RemoveQuery(QueryIds::Ids(vec![]))),
                        QueryType::Remove(_)
                    ));
                    assert!(matches!(
                        QueryType::from(RemoveAliasesQuery(vec![])),
                        QueryType::RemoveAliases(_)
                    ));
                    assert!(matches!(
                        QueryType::from(RemoveIndexQuery("k".into())),
                        QueryType::RemoveIndex(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectAliasesQuery(QueryIds::Ids(vec![]))),
                        QueryType::SelectAliases(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectAllAliasesQuery {}),
                        QueryType::SelectAllAliases(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectAllEdgeCountQuery {}),
                        QueryType::SelectAllEdgeCount(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectIndexesQuery {}),
                        QueryType::SelectIndexes(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectKeyCountQuery(QueryIds::Ids(vec![]))),
                        QueryType::SelectKeyCount(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectKeysQuery(QueryIds::Ids(vec![]))),
                        QueryType::SelectKeys(_)
                    ));
                    assert!(matches!(
                        QueryType::from(SelectNodeCountQuery {}),
                        QueryType::SelectNodeCount(_)
                    ));
                }
            }
        }
    }

    mod query {
        use super::*;

        mod process {
            use super::*;

            type Outcome = Result<QueryResult, (DbErrorCategory, DbErrorType, String)>;

            fn outcome(result: Result<QueryResult, DbError>) -> Outcome {
                result.map_err(|e| (e.category, e.ty, e.description))
            }

            fn scenario<Store: StorageData>(db: &DbImpl<Store>) -> Vec<Outcome> {
                let mut out = vec![];
                let insert = || QueryBuilder::insert();

                out.push(outcome(
                    db.exec_mut(
                        insert()
                            .nodes()
                            .aliases(["a", "b", "c"])
                            .values([
                                vec![("k", 1).into()],
                                vec![("k", 2).into(), ("l", "x").into()],
                                vec![],
                            ])
                            .query(),
                    ),
                ));
                out.push(outcome(db.exec_mut(
                    insert().edges().from(["a", "b"]).to(["b", "c"]).query(),
                )));
                out.push(outcome(db.exec_mut(insert().index("k").query())));
                out.push(outcome(db.exec_mut(insert().aliases("z").ids("c").query())));
                out.push(outcome(
                    db.exec_mut(insert().values([[("k", 5).into()]]).ids("a").query()),
                ));
                out.push(outcome(db.exec_mut(insert().aliases("a").ids("b").query())));
                out.push(outcome(
                    db.exec_mut(insert().aliases(["x", "y"]).ids("a").query()),
                ));
                out.push(outcome(
                    db.exec_mut(insert().edges().from("missing").to("a").query()),
                ));
                out.push(outcome(db.exec(QueryBuilder::select().ids("a").query())));
                out.push(outcome(db.exec(QueryBuilder::select().ids(99).query())));
                out.push(outcome(db.exec(
                    QueryBuilder::select().values("l").ids(["a", "b"]).query(),
                )));
                out.push(outcome(
                    db.exec(QueryBuilder::search().from("a").where_().node().query()),
                ));
                out.push(outcome(db.exec(QueryBuilder::select().aliases().query())));
                out.push(outcome(db.exec(QueryBuilder::select().indexes().query())));
                out.push(outcome(
                    db.exec(QueryBuilder::select().keys().ids("b").query()),
                ));
                out.push(outcome(
                    db.exec(QueryBuilder::select().key_count().ids("b").query()),
                ));
                out.push(outcome(
                    db.exec(QueryBuilder::select().edge_count().ids("b").query()),
                ));
                out.push(outcome(
                    db.exec(QueryBuilder::select().edge_count().query()),
                ));
                out.push(outcome(
                    db.exec(QueryBuilder::select().node_count().query()),
                ));
                out.push(outcome(
                    db.exec_mut(QueryBuilder::remove().values("k").ids("a").query()),
                ));
                out.push(outcome(
                    db.exec_mut(QueryBuilder::remove().aliases("z").query()),
                ));
                out.push(outcome(
                    db.exec_mut(QueryBuilder::remove().index("k").query()),
                ));
                out.push(outcome(
                    db.exec_mut(QueryBuilder::remove().ids("b").query()),
                ));
                out.push(outcome(db.exec(QueryBuilder::select().ids("b").query())));
                out.push(outcome(db.exec(QueryBuilder::select().aliases().query())));
                out
            }

            #[test]
            fn process_should_give_equal_results_on_every_storage() {
                let mapped_file = TestFile::new();
                let plain_file = TestFile::new();
                let memory = scenario(&DbMemory::new("query_process_memory").unwrap());
                let mapped = scenario(&Db::new(mapped_file.file_name()).unwrap());
                let plain = scenario(&DbFile::new(plain_file.file_name()).unwrap());

                assert!(memory.iter().any(|r| r.is_ok()));
                assert!(memory.iter().any(|r| r.is_err()));
                assert_eq!(memory, mapped);
                assert_eq!(memory, plain);
            }

            #[test]
            fn process_should_give_equal_results_on_a_copied_backed_up_and_renamed_database() {
                let backup = TestFile::new();
                let db = graph();
                let expected = snapshot(&db);

                let copy = db.copy("query_process_copy").unwrap();
                db.backup(backup.file_name()).unwrap();
                db.rename("query_process_renamed").unwrap();

                assert_eq!(snapshot(&copy), expected);
                assert_eq!(snapshot(&db), expected);
                assert!(std::fs::metadata(backup.file_name()).unwrap().len() > 0);
            }
        }
    }
}
