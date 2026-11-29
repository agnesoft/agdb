use crate::DbElement;
use crate::DbError;
use crate::DbId;
use crate::Query;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;

/// Query to select all indexes in the database.
///
/// The result will be number of returned indexes and single element
/// with index 0 and the properties corresponding to the names of the indexes
/// (keys) with `u64` values representing number of indexed values in each
/// index.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectIndexesQuery {}

impl Query for SelectIndexesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();
        let indexes = db.indexes();
        result.result = indexes.len() as u64;

        result.elements.push(DbElement {
            id: DbId::default(),
            from: DbId::default(),
            to: DbId::default(),
            values: indexes,
        });

        Ok(result)
    }
}

impl Query for &SelectIndexesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InsertIndexQuery;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn index_counts(result: &QueryResult) -> Vec<(String, u64)> {
        result.elements[0]
            .values
            .iter()
            .map(|kv| (kv.key.to_string(), kv.value.to_u64().unwrap()))
            .collect()
    }

    mod select_indexes_query {
        use super::*;

        #[test]
        fn select_indexes_query_should_clone_compare_and_debug_print() {
            assert_eq!(SelectIndexesQuery {}.clone(), SelectIndexesQuery {});
            assert!(!format!("{:?}", SelectIndexesQuery {}).is_empty());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_indexes_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&SelectIndexesQuery {});
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_indexes_query_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&SelectIndexesQuery {}), "{}");
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_return_one_element_with_a_property_per_index() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();
                    db.exec_mut(InsertIndexQuery("w".into())).unwrap();

                    let result = db.exec(SelectIndexesQuery {}).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(result.elements.len(), 1);
                    assert_eq!(result.elements[0].id.0, 0);
                    assert_eq!(result.elements[0].from.0, 0);
                    assert_eq!(result.elements[0].to.0, 0);
                    assert_eq!(
                        index_counts(&result),
                        vec![("k".to_string(), 2), ("w".to_string(), 2)]
                    );
                }

                #[test]
                fn process_by_reference_should_return_the_indexes() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();
                    let query = SelectIndexesQuery {};

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_without_indexes_should_return_an_empty_element() {
                    let db = TestDb::new("select_indexes_none").unwrap();

                    let result = db.exec(SelectIndexesQuery {}).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(result.elements.len(), 1);
                    assert!(result.elements[0].values.is_empty());
                }

                #[test]
                fn process_should_follow_value_and_index_changes() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", 9).into()]])
                            .ids(3)
                            .query(),
                    )
                    .unwrap();
                    db.exec_mut(QueryBuilder::remove().values("k").ids(1).query())
                        .unwrap();
                    let after_values = db.exec(SelectIndexesQuery {}).unwrap();
                    db.exec_mut(QueryBuilder::remove().index("k").query())
                        .unwrap();
                    let after_index = db.exec(SelectIndexesQuery {}).unwrap();

                    assert_eq!(index_counts(&after_values), vec![("k".to_string(), 2)]);
                    assert_eq!(after_index.result, 0);
                }
            }
        }
    }
}
