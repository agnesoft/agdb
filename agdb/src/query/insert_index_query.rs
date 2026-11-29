use crate::DbError;
use crate::DbValue;
use crate::QueryMut;
use crate::QueryResult;
use crate::StorageData;
use crate::TransactionMut;

/// Query to create a new index on
/// a given key.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct InsertIndexQuery(pub DbValue);

impl QueryMut for InsertIndexQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let result = db.insert_index(&self.0)?;

        Ok(QueryResult {
            result,
            elements: vec![],
        })
    }
}

impl QueryMut for &InsertIndexQuery {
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
    use crate::DbErrorType;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn indexes(db: &TestDb) -> Vec<(String, u64)> {
        db.exec(QueryBuilder::select().indexes().query())
            .unwrap()
            .elements[0]
            .values
            .iter()
            .map(|kv| (kv.key.to_string(), kv.value.to_u64().unwrap()))
            .collect()
    }

    mod insert_index_query {
        use super::*;

        #[test]
        fn insert_index_query_should_clone_compare_and_debug_print() {
            derives(InsertIndexQuery("k".into()), InsertIndexQuery("l".into()));
            derives(InsertIndexQuery(1.into()), InsertIndexQuery("1".into()));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn insert_index_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&InsertIndexQuery("k".into()));
            agdb_round_trip(&InsertIndexQuery(vec![1_u8, 2].into()));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_index_query_should_round_trip_through_serde() {
            serde_round_trip(&InsertIndexQuery("k".into()));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_index_existing_values_and_return_their_count() {
                    let db = graph();

                    let result = db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(result.elements.is_empty());
                    assert_eq!(indexes(&db), vec![("k".to_string(), 2)]);
                }

                #[test]
                fn process_by_reference_should_index_the_key() {
                    let db = graph();
                    let query = InsertIndexQuery("w".into());

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(indexes(&db), vec![("w".to_string(), 2)]);
                }

                #[test]
                fn process_unused_key_should_create_an_empty_index() {
                    let db = graph();

                    let result = db.exec_mut(InsertIndexQuery("missing".into())).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(indexes(&db), vec![("missing".to_string(), 0)]);
                }

                #[test]
                fn process_empty_and_non_string_keys_should_be_indexed() {
                    let db = graph();

                    db.exec_mut(InsertIndexQuery("".into())).unwrap();
                    db.exec_mut(InsertIndexQuery(7.into())).unwrap();

                    assert_eq!(indexes(&db).len(), 2);
                }

                #[test]
                fn process_existing_index_should_fail() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    let error = assert_fails_cleanly(
                        &db,
                        InsertIndexQuery("k".into()),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(error.description, "Index 'k' already exists");
                }

                #[test]
                fn process_should_index_values_inserted_later() {
                    let db = graph();
                    db.exec_mut(InsertIndexQuery("k".into())).unwrap();

                    db.exec_mut(
                        QueryBuilder::insert()
                            .values([[("k", 3).into()]])
                            .ids(3)
                            .query(),
                    )
                    .unwrap();

                    assert_eq!(indexes(&db), vec![("k".to_string(), 3)]);
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(&db, InsertIndexQuery("k".into()));
                }
            }
        }
    }
}
