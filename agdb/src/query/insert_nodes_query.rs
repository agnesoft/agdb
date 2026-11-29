use crate::DbElement;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::StorageData;
use crate::TransactionMut;
use crate::query::query_values::QueryValues;

/// Query to insert nodes to the database. Only one of
/// `count`, `values` or `aliases` need to be given as the
/// implementation will derive the count from the other
/// parameters. If `values` is set to `Single` either `count`
/// or `aliases` must be provided however. If `values` are not
/// set to `Single` there must be enough value for `count/aliases`
/// unless they are not set, and the count is derived from `values`.
///
/// If the `ids` member is empty the query will insert new nodes
/// otherwise it will update the existing nodes. The rules for length
/// of `values` still apply and the search yield or static list must
/// have equal length to the `values` (or the `Single` variant must
/// be used).
///
/// The result will contain number of nodes inserted or updated and elements
/// with their ids but no properties.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct InsertNodesQuery {
    /// Number of nodes to be inserted.
    pub count: u64,

    /// Key value pairs to be associated with
    /// the new nodes.
    pub values: QueryValues,

    /// Aliases of the new nodes.
    pub aliases: Vec<String>,

    /// Optional ids of nodes (optionally a search sub-query).
    /// This can be empty.
    pub ids: QueryIds,
}

impl QueryMut for InsertNodesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();
        let mut ids = vec![];
        let count = std::cmp::max(self.count, self.aliases.len() as u64);
        let query_ids = match &self.ids {
            QueryIds::Ids(ids) => ids
                .iter()
                .map(|query_id| db.db_id(query_id))
                .collect::<Result<Vec<DbId>, DbError>>()?,
            QueryIds::Search(search_query) => search_query.search(&db.read())?,
        };
        let values = match &self.values {
            QueryValues::Single(v) => vec![v; std::cmp::max(query_ids.len(), count as usize)],
            QueryValues::Multi(v) => v.iter().collect(),
        };

        if values.len() < self.aliases.len() {
            return Err(DbError::query(
                DbErrorType::NotEnoughData,
                format!(
                    "Aliases ({}) must be less than or equal to values ({})",
                    self.aliases.len(),
                    values.len()
                ),
            ));
        }

        if !query_ids.is_empty() {
            query_ids.iter().try_for_each(|db_id| {
                if db_id.0 < 0 {
                    Err(DbError::query(DbErrorType::NotAllowed,
                        format!(
                        "The ids for insert or update must all refer to nodes - edge id '{}' found",
                        db_id.0
                        ),
                    ))
                } else {
                    Ok(())
                }
            })?;

            if values.len() != query_ids.len() {
                return Err(DbError::query(
                    DbErrorType::NotEnoughData,
                    format!(
                        "Values ({}) must match ids ({})",
                        values.len(),
                        query_ids.len()
                    ),
                ));
            }

            for ((index, db_id), key_values) in query_ids.iter().enumerate().zip(values) {
                db.reserve_key_value_capacity(*db_id, key_values.len() as u64)?;
                for key_value in key_values {
                    db.insert_or_replace_key_value(*db_id, key_value)?;
                }

                if let Some(alias) = self.aliases.get(index) {
                    db.insert_alias(*db_id, alias)?;
                }

                ids.push(*db_id);
            }
        } else {
            for (index, key_values) in values.iter().enumerate() {
                if let Some(alias) = self.aliases.get(index)
                    && let Some(db_id) = db.read().alias_id(alias)?
                {
                    ids.push(db_id);

                    db.reserve_key_value_capacity(db_id, key_values.len() as u64)?;

                    for key_value in *key_values {
                        db.insert_or_replace_key_value(db_id, key_value)?;
                    }

                    continue;
                }

                let db_id = db.insert_node()?;
                ids.push(db_id);

                if let Some(alias) = self.aliases.get(index) {
                    db.insert_alias(db_id, alias)?;
                }

                db.reserve_key_value_capacity(db_id, key_values.len() as u64)?;

                for key_value in *key_values {
                    db.insert_key_value(db_id, key_value)?;
                }
            }
        }

        result.result = ids.len() as u64;
        result.elements = ids
            .into_iter()
            .map(|id| db.element(id, vec![]))
            .collect::<Result<Vec<DbElement>, DbError>>()?;

        Ok(result)
    }
}

impl QueryMut for &InsertNodesQuery {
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
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn nodes(
        count: u64,
        values: QueryValues,
        aliases: &[&str],
        ids: impl Into<QueryIds>,
    ) -> InsertNodesQuery {
        InsertNodesQuery {
            count,
            values,
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            ids: ids.into(),
        }
    }

    fn new_nodes(count: u64) -> InsertNodesQuery {
        nodes(count, QueryValues::Single(vec![]), &[], Vec::<i64>::new())
    }

    fn kv(key: &str, value: i64) -> DbKeyValue {
        (key, value).into()
    }

    fn values_of(db: &TestDb, id: impl Into<crate::QueryId>) -> Vec<DbKeyValue> {
        db.exec(
            QueryBuilder::select()
                .values(Vec::<crate::DbValue>::new())
                .ids(id)
                .query(),
        )
        .unwrap()
        .elements
        .remove(0)
        .values
    }

    fn node_count(db: &TestDb) -> u64 {
        db.exec(QueryBuilder::select().node_count().query())
            .unwrap()
            .result
    }

    mod insert_nodes_query {
        use super::*;

        #[test]
        fn insert_nodes_query_should_clone_compare_and_debug_print() {
            derives(new_nodes(1), new_nodes(2));
            derives(
                nodes(1, QueryValues::Multi(vec![vec![kv("k", 1)]]), &["a"], 1),
                new_nodes(1),
            );
        }

        #[cfg(feature = "derive")]
        #[test]
        fn insert_nodes_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&new_nodes(0));
            agdb_round_trip(&nodes(
                2,
                QueryValues::Multi(vec![vec![kv("k", 1)], vec![]]),
                &["a", "b"],
                1,
            ));
            agdb_round_trip(&nodes(
                1,
                QueryValues::Single(vec![kv("k", 1)]),
                &[],
                QueryBuilder::search().elements().query(),
            ));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_nodes_query_should_round_trip_through_serde() {
            serde_round_trip(&new_nodes(3));
            serde_round_trip(&nodes(
                1,
                QueryValues::Multi(vec![vec![kv("k", 1)]]),
                &["a"],
                1,
            ));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    let single = QueryValues::Single(vec![kv("k", 5)]);
                    let multi = QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("l", 2)]]);
                    let none = Vec::<i64>::new();
                    let found = QueryBuilder::search().elements().where_().node().query();

                    for q in [
                        nodes(2, single.clone(), &["x", "y"], none.clone()),
                        nodes(0, single.clone(), &["a"], none.clone()),
                        nodes(0, multi.clone(), &["a", "new"], none.clone()),
                        nodes(3, multi.clone(), &[], none),
                        nodes(0, single.clone(), &["z"], "b"),
                        nodes(0, single.clone(), &[], vec![1, 2]),
                        nodes(0, single.clone(), &[], found),
                    ] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_count_should_insert_that_many_nodes() {
                    let db = TestDb::new("insert_nodes_count").unwrap();

                    let result = db.exec_mut(new_nodes(3)).unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(ids(&result), vec![1, 2, 3]);
                    assert!(result.elements.iter().all(|e| e.values.is_empty()));
                    assert_eq!(node_count(&db), 3);
                }

                #[test]
                fn process_by_reference_should_insert_nodes() {
                    let db = TestDb::new("insert_nodes_ref").unwrap();
                    let query = new_nodes(2);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(node_count(&db), 2);
                }

                #[test]
                fn process_zero_should_insert_nothing() {
                    let db = TestDb::new("insert_nodes_zero").unwrap();

                    let result = db.exec_mut(new_nodes(0)).unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                    assert_eq!(node_count(&db), 0);
                }

                #[test]
                fn process_single_values_should_apply_to_every_node() {
                    let db = TestDb::new("insert_nodes_single").unwrap();

                    let result = db
                        .exec_mut(nodes(
                            2,
                            QueryValues::Single(vec![kv("k", 1), kv("l", 2)]),
                            &[],
                            Vec::<i64>::new(),
                        ))
                        .unwrap();

                    assert_eq!(
                        values_of(&db, result.elements[0].id.0),
                        vec![kv("k", 1), kv("l", 2)]
                    );
                    assert_eq!(
                        values_of(&db, result.elements[1].id.0),
                        vec![kv("k", 1), kv("l", 2)]
                    );
                }

                #[test]
                fn process_multi_values_should_define_the_count() {
                    let db = TestDb::new("insert_nodes_multi").unwrap();

                    let result = db
                        .exec_mut(nodes(
                            0,
                            QueryValues::Multi(vec![vec![kv("k", 1)], vec![], vec![kv("k", 3)]]),
                            &[],
                            Vec::<i64>::new(),
                        ))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(values_of(&db, 1), vec![kv("k", 1)]);
                    assert_eq!(values_of(&db, 2), vec![]);
                    assert_eq!(values_of(&db, 3), vec![kv("k", 3)]);
                }

                #[test]
                fn process_aliases_should_name_the_nodes_and_extend_the_count() {
                    let db = TestDb::new("insert_nodes_aliases").unwrap();

                    let result = db
                        .exec_mut(nodes(
                            1,
                            QueryValues::Single(vec![]),
                            &["a", "b", "c"],
                            Vec::<i64>::new(),
                        ))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(
                        db.exec(QueryBuilder::select().aliases().query())
                            .unwrap()
                            .result,
                        3
                    );
                    assert_eq!(
                        db.exec(QueryBuilder::select().ids("c").query())
                            .unwrap()
                            .elements[0]
                            .id
                            .0,
                        3
                    );
                }

                #[test]
                fn process_count_above_aliases_should_leave_the_rest_unnamed() {
                    let db = TestDb::new("insert_nodes_partial_aliases").unwrap();

                    db.exec_mut(nodes(
                        3,
                        QueryValues::Single(vec![]),
                        &["a"],
                        Vec::<i64>::new(),
                    ))
                    .unwrap();

                    assert_eq!(node_count(&db), 3);
                    assert_eq!(
                        db.exec(QueryBuilder::select().aliases().query())
                            .unwrap()
                            .result,
                        1
                    );
                }

                #[test]
                fn process_existing_alias_should_update_that_node_instead_of_inserting() {
                    let db = graph();

                    let result = db
                        .exec_mut(nodes(
                            2,
                            QueryValues::Multi(vec![vec![kv("k", 10)], vec![kv("n", 1)]]),
                            &["a", "new"],
                            Vec::<i64>::new(),
                        ))
                        .unwrap();

                    assert_eq!(ids(&result), vec![1, 4]);
                    assert_eq!(values_of(&db, 1), vec![kv("k", 10)]);
                    assert_eq!(values_of(&db, 4), vec![kv("n", 1)]);
                    assert_eq!(node_count(&db), 4);
                }

                #[test]
                fn process_ids_should_update_existing_nodes() {
                    let db = graph();

                    let result = db
                        .exec_mut(nodes(
                            0,
                            QueryValues::Single(vec![kv("k", 9), kv("z", 1)]),
                            &[],
                            vec![1, 3],
                        ))
                        .unwrap();

                    assert_eq!(ids(&result), vec![1, 3]);
                    assert_eq!(values_of(&db, 1), vec![kv("k", 9), kv("z", 1)]);
                    assert_eq!(values_of(&db, 3), vec![kv("k", 9), kv("z", 1)]);
                    assert_eq!(node_count(&db), 3);
                }

                #[test]
                fn process_ids_with_aliases_should_set_the_aliases() {
                    let db = graph();

                    db.exec_mut(nodes(
                        0,
                        QueryValues::Multi(vec![vec![], vec![]]),
                        &["x", "y"],
                        vec![1, 2],
                    ))
                    .unwrap();

                    assert_eq!(
                        db.exec(QueryBuilder::select().ids("x").query())
                            .unwrap()
                            .elements[0]
                            .id
                            .0,
                        1
                    );
                    assert_eq!(
                        db.exec(QueryBuilder::select().ids("y").query())
                            .unwrap()
                            .elements[0]
                            .id
                            .0,
                        2
                    );
                }

                #[test]
                fn process_ids_by_alias_should_update_existing_nodes() {
                    let db = graph();

                    db.exec_mut(nodes(0, QueryValues::Single(vec![kv("z", 1)]), &[], "b"))
                        .unwrap();

                    assert_eq!(
                        values_of(&db, 2),
                        vec![kv("k", 2), ("l", "x").into(), kv("z", 1)]
                    );
                }

                #[test]
                fn process_search_ids_should_update_the_found_nodes() {
                    let db = graph();
                    let search = QueryBuilder::search()
                        .elements()
                        .where_()
                        .node()
                        .and()
                        .key("k")
                        .value(crate::Comparison::GreaterThan(1.into()))
                        .query();

                    let result = db
                        .exec_mut(nodes(
                            0,
                            QueryValues::Single(vec![kv("hit", 1)]),
                            &[],
                            search,
                        ))
                        .unwrap();

                    assert_eq!(ids(&result), vec![2]);
                    assert_eq!(values_of(&db, 2).last().unwrap(), &kv("hit", 1));
                }

                #[test]
                fn process_search_ids_with_multi_values_of_other_length_should_fail() {
                    let db = graph();
                    let search = QueryBuilder::search().elements().where_().node().query();

                    let error = assert_fails_cleanly(
                        &db,
                        nodes(0, QueryValues::Multi(vec![vec![]]), &[], search),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Values (1) must match ids (3)");
                }

                #[test]
                fn process_more_aliases_than_multi_values_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        nodes(
                            0,
                            QueryValues::Multi(vec![vec![]]),
                            &["x", "y"],
                            Vec::<i64>::new(),
                        ),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(
                        error.description,
                        "Aliases (2) must be less than or equal to values (1)"
                    );
                }

                #[test]
                fn process_ids_with_multi_values_of_other_length_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        nodes(
                            0,
                            QueryValues::Multi(vec![vec![], vec![], vec![]]),
                            &[],
                            vec![1, 2],
                        ),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Values (3) must match ids (2)");
                }

                #[test]
                fn process_ids_with_edge_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        nodes(0, QueryValues::Single(vec![kv("k", 1)]), &[], vec![1, -1]),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(
                        error.description,
                        "The ids for insert or update must all refer to nodes - edge id '-1' found"
                    );
                }

                #[test]
                fn process_missing_ids_should_fail() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        nodes(0, QueryValues::Single(vec![]), &[], vec![1, 99]),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        nodes(0, QueryValues::Single(vec![]), &[], "missing"),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_empty_alias_should_fail_without_inserting_earlier_nodes() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        nodes(
                            2,
                            QueryValues::Single(vec![]),
                            &["ok", ""],
                            Vec::<i64>::new(),
                        ),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(error.description, "Empty alias is not allowed");
                }

                #[test]
                fn process_empty_alias_on_ids_should_fail() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        nodes(0, QueryValues::Single(vec![]), &[""], 1),
                        DbErrorType::NotAllowed,
                    );
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(&db, new_nodes(5));
                    assert_rolls_back(
                        &db,
                        nodes(
                            2,
                            QueryValues::Single(vec![kv("k", 1)]),
                            &["x", "a"],
                            Vec::<i64>::new(),
                        ),
                    );
                    assert_rolls_back(
                        &db,
                        nodes(0, QueryValues::Single(vec![kv("k", 1)]), &["x"], 1),
                    );
                }
            }
        }
    }
}
