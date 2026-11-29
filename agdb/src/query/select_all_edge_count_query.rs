use crate::DbError;
use crate::Query;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;

/// Query to select number of edges in the database.
///
/// The edge count is returned in `QueryResult::result`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectAllEdgeCountQuery {}

impl Query for SelectAllEdgeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        Ok(QueryResult {
            result: db.all_edge_count(),
            elements: vec![],
        })
    }
}

impl Query for &SelectAllEdgeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    mod select_all_edge_count_query {
        use super::*;

        #[test]
        fn select_all_edge_count_query_should_clone_compare_and_debug_print() {
            assert_eq!(
                SelectAllEdgeCountQuery {}.clone(),
                SelectAllEdgeCountQuery {}
            );
            assert!(!format!("{:?}", SelectAllEdgeCountQuery {}).is_empty());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_all_edge_count_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&SelectAllEdgeCountQuery {});
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_all_edge_count_query_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&SelectAllEdgeCountQuery {}), "{}");
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_count_edges_only() {
                    let db = graph();

                    let result = db.exec(SelectAllEdgeCountQuery {}).unwrap();

                    assert_eq!(result.result, 3);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_by_reference_should_count_edges() {
                    let db = graph();
                    let query = SelectAllEdgeCountQuery {};

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_empty_database_should_return_zero() {
                    let db = TestDb::new("select_all_edge_count_empty").unwrap();

                    let result = db.exec(SelectAllEdgeCountQuery {}).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_should_count_nodes_without_edges_as_zero() {
                    let db = TestDb::new("select_all_edge_count_nodes").unwrap();
                    db.exec_mut(QueryBuilder::insert().nodes().count(3).query())
                        .unwrap();

                    assert_eq!(db.exec(SelectAllEdgeCountQuery {}).unwrap().result, 0);
                }

                #[test]
                fn process_should_follow_edge_and_node_removal() {
                    let db = graph();

                    db.exec_mut(QueryBuilder::remove().ids(-1).query()).unwrap();
                    let edge_removed = db.exec(SelectAllEdgeCountQuery {}).unwrap().result;
                    db.exec_mut(QueryBuilder::remove().ids("c").query())
                        .unwrap();
                    let node_removed = db.exec(SelectAllEdgeCountQuery {}).unwrap().result;

                    assert_eq!((edge_removed, node_removed), (2, 0));
                }

                #[test]
                fn process_should_not_count_a_rolled_back_insert() {
                    let db = graph();

                    assert_rolls_back(&db, QueryBuilder::insert().edges().from(1).to(3).query());

                    assert_eq!(db.exec(SelectAllEdgeCountQuery {}).unwrap().result, 3);
                }
            }
        }
    }
}
