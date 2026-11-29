use crate::DbError;
use crate::DbValue;
use crate::QueryMut;
use crate::QueryResult;
use crate::StorageData;
use crate::TransactionMut;

/// Query to remove an existing index on
/// a given key.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveIndexQuery(pub DbValue);

impl QueryMut for RemoveIndexQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let result = db.remove_index(&self.0)?;

        Ok(QueryResult {
            result,
            elements: vec![],
        })
    }
}

impl QueryMut for &RemoveIndexQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbValue;
    use crate::InsertIndexQuery;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn indexed() -> TestDb {
        let db = graph();
        db.exec_mut(InsertIndexQuery("k".into())).unwrap();
        db
    }

    fn index_count(db: &TestDb) -> u64 {
        db.exec(QueryBuilder::select().indexes().query())
            .unwrap()
            .result
    }

    mod remove_index_query {
        use super::*;

        #[test]
        fn remove_index_query_should_clone_compare_and_debug_print() {
            derives(RemoveIndexQuery("k".into()), RemoveIndexQuery("l".into()));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn remove_index_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&RemoveIndexQuery("k".into()));
            agdb_round_trip(&RemoveIndexQuery(DbValue::I64(-1)));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn remove_index_query_should_round_trip_through_serde() {
            serde_round_trip(&RemoveIndexQuery("k".into()));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_remove_the_index_and_return_its_value_count() {
                    let db = indexed();

                    let result = db.exec_mut(RemoveIndexQuery("k".into())).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(result.elements.is_empty());
                    assert_eq!(index_count(&db), 0);
                }

                #[test]
                fn process_by_reference_should_remove_the_index() {
                    let db = indexed();
                    let query = RemoveIndexQuery("k".into());

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(index_count(&db), 0);
                }

                #[test]
                fn process_missing_index_should_return_zero() {
                    let db = indexed();
                    let before = snapshot(&db);

                    let result = db.exec_mut(RemoveIndexQuery("missing".into())).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_twice_should_return_zero_the_second_time() {
                    let db = indexed();

                    db.exec_mut(RemoveIndexQuery("k".into())).unwrap();
                    let result = db.exec_mut(RemoveIndexQuery("k".into())).unwrap();

                    assert_eq!(result.result, 0);
                }

                #[test]
                fn process_should_keep_the_values() {
                    let db = indexed();

                    db.exec_mut(RemoveIndexQuery("k".into())).unwrap();

                    let values = db
                        .exec(QueryBuilder::select().values("k").ids("a").query())
                        .unwrap();
                    assert_eq!(values.elements[0].values[0].value, 1.into());
                }

                #[test]
                fn process_should_roll_back() {
                    let db = indexed();

                    assert_rolls_back(&db, RemoveIndexQuery("k".into()));
                }
            }
        }
    }
}
