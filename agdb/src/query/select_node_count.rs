use crate::DbError;
use crate::Query;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;

/// Query to select number of nodes in the database.
///
/// The node count is returned in `QueryResult::result`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectNodeCountQuery {}

impl Query for SelectNodeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        Ok(QueryResult {
            result: db.node_count(),
            elements: vec![],
        })
    }
}

impl Query for &SelectNodeCountQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    mod select_node_count_query {
        use super::*;

        #[test]
        fn select_node_count_query_should_clone_compare_and_debug_print() {
            assert_eq!(SelectNodeCountQuery {}.clone(), SelectNodeCountQuery {});
            assert!(!format!("{:?}", SelectNodeCountQuery {}).is_empty());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_node_count_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&SelectNodeCountQuery {});
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_node_count_query_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&SelectNodeCountQuery {}), "{}");
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_count_nodes_only() {
                    let db = graph();

                    let result = db.exec(SelectNodeCountQuery {}).unwrap();

                    assert_eq!(result.result, 3);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_by_reference_should_count_nodes() {
                    let db = graph();
                    let query = SelectNodeCountQuery {};

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_empty_database_should_return_zero() {
                    let db = TestDb::new("select_node_count_empty").unwrap();

                    let result = db.exec(SelectNodeCountQuery {}).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_should_follow_inserts_and_removals() {
                    let db = graph();

                    db.exec_mut(QueryBuilder::insert().nodes().count(4).query())
                        .unwrap();
                    let inserted = db.exec(SelectNodeCountQuery {}).unwrap().result;
                    db.exec_mut(QueryBuilder::remove().ids([1, 2, 3, 4]).query())
                        .unwrap();
                    let removed = db.exec(SelectNodeCountQuery {}).unwrap().result;
                    db.exec_mut(QueryBuilder::remove().ids(-3).query()).unwrap();
                    let edge_removed = db.exec(SelectNodeCountQuery {}).unwrap().result;

                    assert_eq!((inserted, removed, edge_removed), (7, 3, 3));
                }

                #[test]
                fn process_should_not_count_a_rolled_back_insert() {
                    let db = graph();

                    assert_rolls_back(&db, QueryBuilder::insert().nodes().count(2).query());

                    assert_eq!(db.exec(SelectNodeCountQuery {}).unwrap().result, 3);
                }
            }
        }
    }
}
