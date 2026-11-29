use crate::DbError;
use crate::DbErrorType;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::TransactionMut;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to insert or update aliases of existing nodes.
/// All `ids` must exist. None of the `aliases` can be empty.
/// If there is an existing alias for any of the elements it
/// will be overwritten with a new one.
///
/// The result will contain number of aliases inserted/updated but no elements.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct InsertAliasesQuery {
    /// Ids to be aliased
    pub ids: QueryIds,

    /// Aliases to be inserted
    pub aliases: Vec<String>,
}

impl QueryMut for InsertAliasesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        match &self.ids {
            QueryIds::Ids(ids) => {
                if ids.len() != self.aliases.len() {
                    return Err(DbError::query(
                        DbErrorType::NotEnoughData,
                        format!(
                            "Ids ({}) must match aliases ({})",
                            ids.len(),
                            self.aliases.len()
                        ),
                    ));
                }

                for (id, alias) in ids.iter().zip(&self.aliases) {
                    let db_id = db.db_id(id)?;
                    db.insert_alias(db_id, alias)?;
                    result.result += 1;
                }
            }
            QueryIds::Search(search_query) => {
                let db_ids = search_query.search(&db.read())?;

                if db_ids.len() != self.aliases.len() {
                    return Err(DbError::query(
                        DbErrorType::NotEnoughData,
                        format!(
                            "Search results ({}) must match aliases ({})",
                            db_ids.len(),
                            self.aliases.len()
                        ),
                    ));
                }

                for (db_id, alias) in db_ids.iter().zip(&self.aliases) {
                    db.insert_alias(*db_id, alias)?;
                    result.result += 1;
                }
            }
        }

        Ok(result)
    }
}

impl QueryMut for &InsertAliasesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl SearchQueryBuilder for InsertAliasesQuery {
    fn search_mut(&mut self) -> &mut SearchQuery {
        if let QueryIds::Search(search) = &mut self.ids {
            search
        } else {
            panic!("Expected search query");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn query(ids: impl Into<QueryIds>, aliases: &[&str]) -> InsertAliasesQuery {
        InsertAliasesQuery {
            ids: ids.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    fn search() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn aliases(db: &TestDb) -> Vec<(i64, String)> {
        db.exec(QueryBuilder::select().aliases().query())
            .unwrap()
            .elements
            .iter()
            .map(|e| (e.id.0, e.values[0].value.to_string()))
            .collect()
    }

    mod insert_aliases_query {
        use super::*;

        #[test]
        fn insert_aliases_query_should_clone_compare_and_debug_print() {
            derives(query(1, &["a"]), query(1, &["b"]));
            derives(query(search(), &["a"]), query(1, &["a"]));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn insert_aliases_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&query(1, &["a"]));
            agdb_round_trip(&query(search(), &["a", "b"]));
            agdb_round_trip(&query(Vec::<i64>::new(), &[]));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_aliases_query_should_round_trip_through_serde() {
            serde_round_trip(&query(1, &["a"]));
            serde_round_trip(&query(search(), &["a", "b"]));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    let found = QueryBuilder::search().from("a").limit(1).query();

                    for q in [
                        query(vec![1, 2], &["x", "y"]),
                        query("a", &["z"]),
                        query(found, &["w"]),
                    ] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_ids_should_insert_aliases() {
                    let db = graph();

                    let result = db.exec_mut(query(vec![1, 3], &["x", "y"])).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(result.elements.is_empty());
                    assert_eq!(
                        aliases(&db),
                        vec![(2, "b".into()), (1, "x".into()), (3, "y".into())]
                    );
                }

                #[test]
                fn process_by_reference_should_insert_aliases() {
                    let db = graph();
                    let query = query(1, &["x"]);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert!(aliases(&db).contains(&(1, "x".into())));
                }

                #[test]
                fn process_aliases_of_ids_should_resolve_to_the_nodes() {
                    let db = graph();

                    db.exec_mut(query(vec!["a", "c"], &["x", "y"])).unwrap();

                    assert!(aliases(&db).contains(&(1, "x".into())));
                    assert!(aliases(&db).contains(&(3, "y".into())));
                }

                #[test]
                fn process_empty_should_insert_nothing() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.exec_mut(query(Vec::<i64>::new(), &[])).unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_existing_alias_should_replace_it() {
                    let db = graph();

                    db.exec_mut(query(1, &["x"])).unwrap();

                    let all = aliases(&db);
                    assert!(all.contains(&(1, "x".into())));
                    assert!(!all.iter().any(|(_, a)| a == "a"));
                    assert!(db.exec(QueryBuilder::select().ids("a").query()).is_err());
                    assert_eq!(
                        db.exec(QueryBuilder::select().ids("x").query())
                            .unwrap()
                            .ids(),
                        vec![crate::DbId(1)]
                    );
                }

                #[test]
                fn process_alias_of_another_node_should_move_it() {
                    let db = graph();

                    db.exec_mut(query(2, &["a"])).unwrap();

                    assert_eq!(
                        db.exec(QueryBuilder::select().ids("a").query())
                            .unwrap()
                            .ids(),
                        vec![crate::DbId(2)]
                    );
                    assert_eq!(aliases(&db).len(), 2);
                }

                #[test]
                fn process_same_node_twice_should_keep_the_last_alias() {
                    let db = graph();

                    let result = db.exec_mut(query(vec![1, 1], &["x", "y"])).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(aliases(&db).contains(&(1, "y".into())));
                    assert!(!aliases(&db).iter().any(|(_, a)| a == "x"));
                }

                #[test]
                fn process_search_should_insert_aliases_in_search_order() {
                    let db = graph();
                    let mut search = search();
                    search.limit = 2;

                    let result = db.exec_mut(query(search, &["x", "y"])).unwrap();

                    assert_eq!(result.result, 2);
                    assert!(aliases(&db).contains(&(1, "x".into())));
                    assert!(aliases(&db).contains(&(2, "y".into())));
                }

                #[test]
                fn process_search_with_wrong_number_of_aliases_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        query(search(), &["x"]),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(
                        error.description,
                        "Search results (3) must match aliases (1)"
                    );
                }

                #[test]
                fn process_ids_with_wrong_number_of_aliases_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        query(vec![1, 2], &["x"]),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Ids (2) must match aliases (1)");
                    assert_fails_cleanly(&db, query(1, &[]), DbErrorType::NotEnoughData);
                    assert_fails_cleanly(
                        &db,
                        query(Vec::<i64>::new(), &["x"]),
                        DbErrorType::NotEnoughData,
                    );
                }

                #[test]
                fn process_missing_id_should_fail_without_partial_insert() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        query(vec![1, 99], &["x", "y"]),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        query(vec![1, 0], &["x", "y"]),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        query(vec!["a", "missing"], &["x", "y"]),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_empty_alias_should_fail_without_partial_insert() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        query(vec![1, 2], &["x", ""]),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(error.description, "Empty alias is not allowed");
                }

                #[test]
                fn process_edge_id_should_fail() {
                    let db = graph();

                    let error =
                        assert_fails_cleanly(&db, query(-1, &["x"]), DbErrorType::NotAllowed);

                    assert_eq!(error.description, "Edges cannot have aliases: 'x' on '-1'");
                }

                #[test]
                fn process_failed_in_transaction_should_roll_back_earlier_queries() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db.transaction_mut(|t| {
                        t.exec_mut(query(1, &["x"])).unwrap();
                        t.exec_mut(query(99, &["y"])).map(|_| ())
                    });

                    assert!(result.is_err());
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(&db, query(vec![1, 2], &["x", "y"]));
                    assert_rolls_back(&db, query(search(), &["x", "y", "z"]));
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = query(search(), &[]);

                    query.search_mut().limit = 3;

                    assert_eq!(
                        query.ids,
                        QueryIds::Search(SearchQuery {
                            limit: 3,
                            ..search()
                        })
                    );
                }

                #[test]
                #[should_panic(expected = "Expected search query")]
                fn search_mut_without_search_should_panic() {
                    query(1, &[]).search_mut();
                }
            }
        }
    }
}
