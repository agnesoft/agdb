use crate::DbError;
use crate::Query;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;

/// Query to select all aliases in the database.
///
/// The result will be number of returned aliases and list
/// of elements with a single property `String("alias")` holding
/// the value `String`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct SelectAllAliasesQuery {}

impl Query for SelectAllAliasesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        let mut aliases = db.aliases()?;
        aliases.sort();
        result.elements.reserve(aliases.len());
        result.result = aliases.len() as u64;

        for alias in aliases {
            result
                .elements
                .push(db.element(alias.1, vec![("alias", alias.0).into()])?);
        }

        Ok(result)
    }
}

impl Query for &SelectAllAliasesQuery {
    fn process<Store: StorageData>(&self, db: &Transaction<Store>) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn pairs(result: &QueryResult) -> Vec<(i64, String)> {
        result
            .elements
            .iter()
            .map(|e| (e.id.0, e.values[0].value.to_string()))
            .collect()
    }

    mod select_all_aliases_query {
        use super::*;

        #[test]
        fn select_all_aliases_query_should_clone_compare_and_debug_print() {
            assert_eq!(SelectAllAliasesQuery {}.clone(), SelectAllAliasesQuery {});
            assert!(!format!("{:?}", SelectAllAliasesQuery {}).is_empty());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn select_all_aliases_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&SelectAllAliasesQuery {});
        }

        #[cfg(feature = "serde")]
        #[test]
        fn select_all_aliases_query_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&SelectAllAliasesQuery {}), "{}");
        }

        mod query {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    assert_exec_survives_read_faults(SelectAllAliasesQuery {});
                }

                #[test]
                fn process_should_return_all_aliases_sorted_by_alias() {
                    let db = TestDb::new("select_all_aliases_sorted").unwrap();
                    db.exec_mut(
                        QueryBuilder::insert()
                            .nodes()
                            .aliases(["zeta", "alpha", "mid"])
                            .query(),
                    )
                    .unwrap();

                    let result = db.exec(SelectAllAliasesQuery {}).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(
                        pairs(&result),
                        vec![
                            (2, "alpha".to_string()),
                            (3, "mid".to_string()),
                            (1, "zeta".to_string())
                        ]
                    );
                    assert_eq!(result.elements[0].values[0].key, "alias".into());
                }

                #[test]
                fn process_by_reference_should_return_aliases() {
                    let db = graph();
                    let query = SelectAllAliasesQuery {};

                    let result = db.exec(&query).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(db.exec(query).unwrap(), result);
                }

                #[test]
                fn process_without_aliases_should_return_nothing() {
                    let db = TestDb::new("select_all_aliases_none").unwrap();
                    db.exec_mut(QueryBuilder::insert().nodes().count(2).query())
                        .unwrap();

                    let result = db.exec(SelectAllAliasesQuery {}).unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_empty_database_should_return_nothing() {
                    let db = TestDb::new("select_all_aliases_empty").unwrap();

                    let result = db.exec(SelectAllAliasesQuery {}).unwrap();

                    assert_eq!(result, QueryResult::default());
                }

                #[test]
                fn process_should_reflect_alias_changes() {
                    let db = graph();

                    db.exec_mut(QueryBuilder::remove().aliases("a").query())
                        .unwrap();
                    db.exec_mut(QueryBuilder::insert().aliases("new").ids(1).query())
                        .unwrap();
                    db.exec_mut(QueryBuilder::insert().aliases("b2").ids("b").query())
                        .unwrap();

                    let result = db.exec(SelectAllAliasesQuery {}).unwrap();

                    assert_eq!(
                        pairs(&result),
                        vec![
                            (2, "b2".to_string()),
                            (3, "c".to_string()),
                            (1, "new".to_string())
                        ]
                    );
                }

                #[test]
                fn process_should_drop_aliases_of_removed_nodes() {
                    let db = graph();

                    db.exec_mut(QueryBuilder::remove().ids("b").query())
                        .unwrap();

                    let result = db.exec(SelectAllAliasesQuery {}).unwrap();

                    assert_eq!(
                        pairs(&result),
                        vec![(1, "a".to_string()), (3, "c".to_string())]
                    );
                }
            }
        }
    }
}
