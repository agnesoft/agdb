use crate::DbError;
use crate::QueryMut;
use crate::QueryResult;
use crate::StorageData;
use crate::TransactionMut;

/// Query to remove aliases from the database. It
/// is not an error if an alias to be removed already
/// does not exist.
///
/// The result will be a number signifying how
/// many aliases have been actually removed.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct RemoveAliasesQuery(pub Vec<String>);

impl QueryMut for RemoveAliasesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        for alias in &self.0 {
            if db.remove_alias(alias)? {
                result.result += 1;
            }
        }

        Ok(result)
    }
}

impl QueryMut for &RemoveAliasesQuery {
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
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn query(aliases: &[&str]) -> RemoveAliasesQuery {
        RemoveAliasesQuery(aliases.iter().map(|a| a.to_string()).collect())
    }

    fn alias_count(db: &TestDb) -> u64 {
        db.exec(QueryBuilder::select().aliases().query())
            .unwrap()
            .result
    }

    mod remove_aliases_query {
        use super::*;

        #[test]
        fn remove_aliases_query_should_clone_compare_and_debug_print() {
            derives(query(&["a"]), query(&["b"]));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn remove_aliases_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&query(&["a", "b"]));
            agdb_round_trip(&query(&[]));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn remove_aliases_query_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&query(&["a"])), r#"["a"]"#);
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_remove_aliases_and_keep_the_elements() {
                    let db = graph();

                    let result = db.exec_mut(query(&["a", "c"])).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(result.elements.is_empty());
                    assert_eq!(alias_count(&db), 1);
                    assert!(db.exec(QueryBuilder::select().ids("a").query()).is_err());
                    assert!(db.exec(QueryBuilder::select().ids(1).query()).is_ok());
                    assert!(db.exec(QueryBuilder::select().ids(3).query()).is_ok());
                }

                #[test]
                fn process_by_reference_should_remove_aliases() {
                    let db = graph();
                    let query = query(&["b"]);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(alias_count(&db), 2);
                }

                #[test]
                fn process_missing_aliases_should_be_skipped() {
                    let db = graph();

                    let result = db.exec_mut(query(&["missing", "a", "other"])).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(alias_count(&db), 2);
                }

                #[test]
                fn process_empty_should_remove_nothing() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.exec_mut(query(&[])).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_duplicate_alias_should_count_once() {
                    let db = graph();

                    let result = db.exec_mut(query(&["a", "a"])).unwrap();

                    assert_eq!(result.result, 1);
                }

                #[test]
                fn process_should_allow_reusing_the_alias() {
                    let db = graph();

                    db.exec_mut(query(&["a"])).unwrap();
                    db.exec_mut(QueryBuilder::insert().aliases("a").ids(2).query())
                        .unwrap();

                    let selected = db.exec(QueryBuilder::select().ids("a").query()).unwrap();
                    assert_eq!(selected.elements[0].id.0, 2);
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(&db, query(&["a", "b", "c"]));
                }
            }
        }
    }
}
