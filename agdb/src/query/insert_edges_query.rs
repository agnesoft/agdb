use crate::DbElement;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::DbKeyValue;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::StorageData;
use crate::Transaction;
use crate::TransactionMut;
use crate::query::query_values::QueryValues;

/// Query to inserts edges to the database. The `from`
/// and `to` ids must exist in the database. There must be
/// enough `values` for all new edges unless set to `Single`
/// in which case they will be uniformly applied to all new
/// edges. The `each` flag is only useful if `from` and `to` are
/// symmetric (same length) but you still want to connect every
/// origin to every destination. By default it would connect only
/// the pairs. For asymmetric inserts `each` is assumed.
///
/// If the `ids` member is empty the query will insert new edges
/// otherwise it will update the existing edges. The rules for length
/// of `values` still apply and the search yield or static list must
/// have equal length to the `values` (or the `Single` variant must
/// be used).
///
/// If `from` or `to` resolves to no nodes (e.g. an empty list or a search
/// that found nothing) and `ids` is empty the query succeeds and inserts
/// nothing, so "search and insert if found" needs no transaction logic. Only
/// `QueryValues::Multi` with values that do not match the (zero) count still
/// fails.
///
/// The result will contain number of edges inserted or updated and elements
/// with their ids, origin and destination, but no properties.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct InsertEdgesQuery {
    /// Origins
    pub from: QueryIds,

    /// Destinations
    pub to: QueryIds,

    /// Optional ids of edges (optionally a search sub-query).
    /// This can be empty.
    pub ids: QueryIds,

    /// Key value pairs to be associated with
    /// the new edges.
    pub values: QueryValues,

    /// If `true` create an edge between each origin
    /// and destination.
    pub each: bool,
}

impl QueryMut for InsertEdgesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        let query_ids = match &self.ids {
            QueryIds::Ids(ids) => ids
                .iter()
                .map(|query_id| db.db_id(query_id))
                .collect::<Result<Vec<DbId>, DbError>>()?,
            QueryIds::Search(search_query) => search_query.search(&db.read())?,
        };

        let ids = if !query_ids.is_empty() {
            query_ids.iter().try_for_each(|db_id| {
                if db_id.0 > 0 {
                    Err(DbError::query(DbErrorType::NotAllowed,
                        format!(
                        "The ids for insert or update must all refer to edges - node id '{}' found",
                        db_id.0
                        ),
                    ))
                } else {
                    Ok(())
                }
            })?;

            let mut ids = vec![];

            for (db_id, key_values) in query_ids.iter().zip(self.values(query_ids.len())?) {
                db.reserve_key_value_capacity(*db_id, key_values.len() as u64)?;
                for key_value in key_values {
                    db.insert_or_replace_key_value(*db_id, key_value)?;
                }

                ids.push(*db_id);
            }

            ids
        } else {
            let from = Self::db_ids(&self.from, &db.read())?;
            let to: Vec<DbId> = Self::db_ids(&self.to, &db.read())?;

            if self.each || from.len() != to.len() {
                self.many_to_many_each(db, &from, &to)?
            } else {
                self.many_to_many(db, &from, &to)?
            }
        };

        result.result = ids.len() as u64;
        result.elements = ids
            .into_iter()
            .map(|id| db.element(id, vec![]))
            .collect::<Result<Vec<DbElement>, DbError>>()?;

        Ok(result)
    }
}

impl QueryMut for &InsertEdgesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

impl InsertEdgesQuery {
    fn db_ids<Store: StorageData>(
        query_ids: &QueryIds,
        db: &Transaction<Store>,
    ) -> Result<Vec<DbId>, DbError> {
        Ok(match &query_ids {
            QueryIds::Ids(query_ids) => {
                let mut ids = Vec::with_capacity(query_ids.len());

                for query_id in query_ids {
                    ids.push(db.db_id(query_id)?);
                }

                ids
            }
            QueryIds::Search(search_query) => search_query
                .search(db)?
                .into_iter()
                .filter(|id| id.0 > 0)
                .collect(),
        })
    }

    fn many_to_many<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
        from: &[DbId],
        to: &[DbId],
    ) -> Result<Vec<DbId>, DbError> {
        let mut ids = Vec::with_capacity(from.len());
        let values = self.values(from.len())?;

        for ((from, to), key_values) in from.iter().zip(to).zip(values) {
            let db_id = db.insert_edge(*from, *to)?;
            ids.push(db_id);

            db.reserve_key_value_capacity(db_id, key_values.len() as u64)?;

            for key_value in key_values {
                db.insert_key_value(db_id, key_value)?;
            }
        }

        Ok(ids)
    }

    fn many_to_many_each<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
        from: &[DbId],
        to: &[DbId],
    ) -> Result<Vec<DbId>, DbError> {
        let count = from.len() * to.len();
        let mut ids = Vec::with_capacity(count);
        let values = self.values(count)?;
        let mut index = 0;

        for from in from {
            for to in to {
                let db_id = db.insert_edge(*from, *to)?;
                ids.push(db_id);

                db.reserve_key_value_capacity(db_id, values[index].len() as u64)?;

                for key_value in values[index] {
                    db.insert_key_value(db_id, key_value)?;
                }

                index += 1;
            }
        }

        Ok(ids)
    }

    fn values(&self, count: usize) -> Result<Vec<&Vec<DbKeyValue>>, DbError> {
        let values = match &self.values {
            QueryValues::Single(v) => vec![v; count],
            QueryValues::Multi(v) => v.iter().collect(),
        };

        if values.len() != count {
            return Err(DbError::query(
                DbErrorType::NotEnoughData,
                format!("Values ({}) must match count ({count})", values.len()),
            ));
        }

        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbKeyValue;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn edges(
        from: impl Into<QueryIds>,
        to: impl Into<QueryIds>,
        values: QueryValues,
        each: bool,
    ) -> InsertEdgesQuery {
        InsertEdgesQuery {
            from: from.into(),
            to: to.into(),
            ids: QueryIds::Ids(vec![]),
            values,
            each,
        }
    }

    fn update(ids: impl Into<QueryIds>, values: QueryValues) -> InsertEdgesQuery {
        InsertEdgesQuery {
            from: QueryIds::Ids(vec![]),
            to: QueryIds::Ids(vec![]),
            ids: ids.into(),
            values,
            each: false,
        }
    }

    fn none() -> QueryValues {
        QueryValues::Single(vec![])
    }

    fn kv(key: &str, value: i64) -> DbKeyValue {
        (key, value).into()
    }

    fn endpoints(result: &QueryResult) -> Vec<(i64, i64, i64)> {
        result
            .elements
            .iter()
            .map(|e| (e.id.0, e.from.0, e.to.0))
            .collect()
    }

    fn edge_values(db: &TestDb, id: i64) -> Vec<DbKeyValue> {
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

    fn edge_count(db: &TestDb) -> u64 {
        db.exec(QueryBuilder::select().edge_count().query())
            .unwrap()
            .result
    }

    mod insert_edges_query {
        use super::*;

        #[test]
        fn insert_edges_query_should_clone_compare_and_debug_print() {
            derives(edges(1, 2, none(), false), edges(1, 2, none(), true));
            derives(edges(1, 2, none(), false), edges(1, 3, none(), false));
            derives(update(-1, none()), edges(1, 2, none(), false));
        }

        #[cfg(feature = "derive")]
        #[test]
        fn insert_edges_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&edges(1, 2, none(), false));
            agdb_round_trip(&edges(
                vec![1, 2],
                QueryBuilder::search().elements().query(),
                QueryValues::Multi(vec![vec![kv("k", 1)], vec![]]),
                true,
            ));
            agdb_round_trip(&update(-1, QueryValues::Single(vec![kv("k", 1)])));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_edges_query_should_round_trip_through_serde() {
            serde_round_trip(&edges(1, 2, none(), false));
            serde_round_trip(&update(-1, QueryValues::Single(vec![kv("k", 1)])));
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_pairs_with_too_few_values_should_fail() {
                    let db = graph();
                    let values = QueryValues::Multi(vec![vec![kv("k", 1)]]);

                    assert_fails_cleanly(
                        &db,
                        edges(vec![1, 2], vec![2, 3], values, false),
                        DbErrorType::NotEnoughData,
                    );
                }

                #[test]
                fn process_should_survive_read_faults() {
                    let all = || QueryBuilder::search().elements().query();
                    let multi = QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("k", 2)]]);
                    let hit = QueryValues::Single(vec![kv("w", 9), kv("n", 1)]);

                    for q in [
                        edges(vec![1, 2], vec![3, 1], none(), false),
                        edges(vec![1, 2], vec![2, 3], multi.clone(), false),
                        edges(1, vec![2, 3], multi.clone(), false),
                        edges(vec![1, 2], vec![2, 3], hit.clone(), true),
                        edges(1, all(), none(), false),
                        edges(all(), 1, none(), true),
                        update(vec![-1, -3], hit.clone()),
                        update(vec![-1, -2], multi),
                        update(
                            QueryBuilder::search().elements().where_().edge().query(),
                            hit,
                        ),
                    ] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_should_connect_pairs() {
                    let db = graph();

                    let result = db
                        .exec_mut(edges(vec![1, 2], vec![3, 1], none(), false))
                        .unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(endpoints(&result), vec![(-4, 1, 3), (-5, 2, 1)]);
                    assert!(result.elements.iter().all(|e| e.values.is_empty()));
                    assert_eq!(edge_count(&db), 5);
                }

                #[test]
                fn process_by_reference_should_connect_nodes() {
                    let db = graph();
                    let query = edges(1, 2, none(), false);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(endpoints(&result), vec![(-4, 1, 2)]);
                }

                #[test]
                fn process_aliases_should_resolve_to_nodes() {
                    let db = graph();

                    let result = db.exec_mut(edges("c", "a", none(), false)).unwrap();

                    assert_eq!(endpoints(&result), vec![(-4, 3, 1)]);
                }

                #[test]
                fn process_each_should_connect_every_origin_to_every_destination() {
                    let db = graph();

                    let result = db
                        .exec_mut(edges(vec![1, 2], vec![2, 3], none(), true))
                        .unwrap();

                    assert_eq!(
                        endpoints(&result),
                        vec![(-4, 1, 2), (-5, 1, 3), (-6, 2, 2), (-7, 2, 3)]
                    );
                }

                #[test]
                fn process_asymmetric_should_connect_every_origin_to_every_destination() {
                    let db = graph();

                    let result = db.exec_mut(edges(1, vec![2, 3], none(), false)).unwrap();

                    assert_eq!(endpoints(&result), vec![(-4, 1, 2), (-5, 1, 3)]);
                }

                #[test]
                fn process_self_loops_and_parallel_edges_should_be_allowed() {
                    let db = graph();

                    let result = db
                        .exec_mut(edges(vec![1, 1], vec![1, 2], none(), false))
                        .unwrap();

                    assert_eq!(endpoints(&result), vec![(-4, 1, 1), (-5, 1, 2)]);
                }

                #[test]
                fn process_single_values_should_apply_to_every_edge() {
                    let db = graph();

                    db.exec_mut(edges(
                        vec![1, 2],
                        vec![3, 3],
                        QueryValues::Single(vec![kv("k", 1)]),
                        false,
                    ))
                    .unwrap();

                    assert_eq!(edge_values(&db, -4), vec![kv("k", 1)]);
                    assert_eq!(edge_values(&db, -5), vec![kv("k", 1)]);
                }

                #[test]
                fn process_single_values_with_each_should_apply_to_every_edge() {
                    let db = graph();

                    db.exec_mut(edges(
                        vec![1, 2],
                        vec![2, 3],
                        QueryValues::Single(vec![kv("k", 1)]),
                        true,
                    ))
                    .unwrap();

                    for id in -7..=-4 {
                        assert_eq!(edge_values(&db, id), vec![kv("k", 1)], "id: {id}");
                    }
                }

                #[test]
                fn process_multi_values_should_apply_per_edge() {
                    let db = graph();

                    db.exec_mut(edges(
                        vec![1, 2],
                        vec![3, 3],
                        QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("k", 2), kv("l", 3)]]),
                        false,
                    ))
                    .unwrap();

                    assert_eq!(edge_values(&db, -4), vec![kv("k", 1)]);
                    assert_eq!(edge_values(&db, -5), vec![kv("k", 2), kv("l", 3)]);
                }

                #[test]
                fn process_multi_values_with_each_should_apply_in_origin_major_order() {
                    let db = graph();

                    db.exec_mut(edges(
                        1,
                        vec![2, 3],
                        QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("k", 2)]]),
                        false,
                    ))
                    .unwrap();

                    assert_eq!(edge_values(&db, -4), vec![kv("k", 1)]);
                    assert_eq!(edge_values(&db, -5), vec![kv("k", 2)]);
                }

                #[test]
                fn process_search_origins_and_destinations_should_skip_edges() {
                    let db = graph();
                    let all = QueryBuilder::search().elements().query();

                    let result = db.exec_mut(edges(1, all, none(), false)).unwrap();

                    assert_eq!(endpoints(&result), vec![(-4, 1, 1), (-5, 1, 2), (-6, 1, 3)]);
                }

                #[test]
                fn process_ids_should_update_existing_edges() {
                    let db = graph();

                    let result = db
                        .exec_mut(update(
                            vec![-1, -3],
                            QueryValues::Single(vec![kv("w", 9), kv("n", 1)]),
                        ))
                        .unwrap();

                    assert_eq!(endpoints(&result), vec![(-1, 1, 2), (-3, 1, 3)]);
                    assert_eq!(edge_values(&db, -1), vec![kv("w", 9), kv("n", 1)]);
                    assert_eq!(edge_values(&db, -3), vec![kv("w", 9), kv("n", 1)]);
                    assert_eq!(edge_count(&db), 3);
                }

                #[test]
                fn process_ids_with_multi_values_should_update_per_edge() {
                    let db = graph();

                    db.exec_mut(update(
                        vec![-1, -2],
                        QueryValues::Multi(vec![vec![kv("w", 10)], vec![kv("w", 20)]]),
                    ))
                    .unwrap();

                    assert_eq!(edge_values(&db, -1), vec![kv("w", 10)]);
                    assert_eq!(edge_values(&db, -2), vec![kv("w", 20)]);
                }

                #[test]
                fn process_search_ids_should_update_the_found_edges() {
                    let db = graph();
                    let search = QueryBuilder::search()
                        .elements()
                        .where_()
                        .edge()
                        .and()
                        .key("w")
                        .value(crate::Comparison::GreaterThan(1.into()))
                        .query();

                    let result = db
                        .exec_mut(update(search, QueryValues::Single(vec![kv("hit", 1)])))
                        .unwrap();

                    assert_eq!(endpoints(&result), vec![(-2, 2, 3)]);
                    assert_eq!(edge_values(&db, -2), vec![kv("w", 2), kv("hit", 1)]);
                }

                #[test]
                fn process_ids_with_node_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        update(vec![-1, 1], none()),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(
                        error.description,
                        "The ids for insert or update must all refer to edges - node id '1' found"
                    );
                }

                #[test]
                fn process_missing_edge_ids_should_fail() {
                    let db = graph();

                    assert_fails_cleanly(&db, update(-99, none()), DbErrorType::NotFound);
                    assert_fails_cleanly(&db, update("missing", none()), DbErrorType::NotFound);
                }

                #[test]
                fn process_ids_with_wrong_number_of_values_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        update(vec![-1, -2], QueryValues::Multi(vec![vec![]])),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Values (1) must match count (2)");
                }

                #[test]
                fn process_wrong_number_of_values_should_fail() {
                    let db = graph();

                    let pairs = assert_fails_cleanly(
                        &db,
                        edges(
                            vec![1, 2],
                            vec![2, 3],
                            QueryValues::Multi(vec![vec![]]),
                            false,
                        ),
                        DbErrorType::NotEnoughData,
                    );
                    let each = assert_fails_cleanly(
                        &db,
                        edges(
                            vec![1, 2],
                            vec![2, 3],
                            QueryValues::Multi(vec![vec![]]),
                            true,
                        ),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(pairs.description, "Values (1) must match count (2)");
                    assert_eq!(each.description, "Values (1) must match count (4)");
                }

                #[test]
                fn process_empty_origins_with_single_values_should_insert_nothing() {
                    let db = graph();

                    for each in [false, true] {
                        let result = db
                            .exec_mut(edges(Vec::<i64>::new(), 1, none(), each))
                            .unwrap();

                        assert_eq!(result.result, 0);
                        assert!(result.elements.is_empty());
                    }
                }

                #[test]
                fn process_empty_destinations_with_single_values_should_insert_nothing() {
                    let db = graph();

                    let result = db
                        .exec_mut(edges(
                            vec![1, 2],
                            Vec::<i64>::new(),
                            QueryValues::Single(vec![kv("k", 1)]),
                            false,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_empty_search_origins_should_insert_nothing() {
                    let db = graph();
                    let found = QueryBuilder::search()
                        .from(1)
                        .where_()
                        .key("missing")
                        .value(1)
                        .query();

                    let result = db.exec_mut(edges(found, 1, none(), false)).unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_empty_origins_with_mismatched_multi_values_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        edges(
                            Vec::<i64>::new(),
                            1,
                            QueryValues::Multi(vec![vec![]]),
                            false,
                        ),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Values (1) must match count (0)");
                }

                #[test]
                fn process_empty_origins_with_empty_multi_values_should_insert_nothing() {
                    let db = graph();

                    let result = db
                        .exec_mut(edges(
                            Vec::<i64>::new(),
                            1,
                            QueryValues::Multi(vec![]),
                            false,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert!(result.elements.is_empty());
                }

                #[test]
                fn process_missing_endpoints_should_fail_without_partial_insert() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        edges(vec![1, 99], vec![2, 3], none(), false),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        edges(1, "missing", none(), false),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        edges("missing", 1, none(), false),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_edge_as_endpoint_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        edges(-1, 1, none(), false),
                        DbErrorType::InvalidIndex,
                    );

                    assert_eq!(error.description, "'-1' is invalid index");
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(
                        &db,
                        edges(
                            vec![1, 2],
                            vec![2, 3],
                            QueryValues::Single(vec![kv("k", 1)]),
                            true,
                        ),
                    );
                    assert_rolls_back(
                        &db,
                        update(vec![-1, -2], QueryValues::Single(vec![kv("w", 7)])),
                    );
                }
            }
        }
    }
}
