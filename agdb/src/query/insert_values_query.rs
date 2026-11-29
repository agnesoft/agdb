use crate::Amend;
use crate::DbError;
use crate::DbErrorType;
use crate::DbId;
use crate::DbKeyValue;
use crate::QueryId;
use crate::QueryIds;
use crate::QueryMut;
use crate::QueryResult;
use crate::SearchQuery;
use crate::StorageData;
use crate::TransactionMut;
use crate::query::query_values::QueryValues;
use crate::query_builder::search::SearchQueryBuilder;

/// Query to insert or update key-value pairs (properties)
/// to existing elements in the database. All `ids` must exist
/// in the database. If `values` is set to `Single` the properties
/// will be inserted uniformly to all `ids` otherwise there must be
/// enough `values` for all `ids`.
///
/// The result will be number of inserted/updated values and inserted new
/// elements (nodes).
///
/// NOTE: The result is NOT number of affected elements but individual properties.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub struct InsertValuesQuery {
    /// Ids whose properties should be updated
    pub ids: QueryIds,

    /// Key value pairs to be inserted to the existing elements.
    pub values: QueryValues,

    /// Amend operation. `None` (default) overwrites existing values,
    /// `Add` increments/appends, `Remove` decrements/removes-from.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Amend::is_none")
    )]
    pub amend: Amend,
}

impl QueryMut for InsertValuesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        let mut result = QueryResult::default();

        match &self.ids {
            QueryIds::Ids(ids) => match &self.values {
                QueryValues::Single(values) => {
                    for id in ids {
                        insert_values(db, id, values, &self.amend, &mut result)?;
                    }
                }
                QueryValues::Multi(values) => {
                    if ids.len() != values.len() {
                        return Err(DbError::query(
                            DbErrorType::NotEnoughData,
                            format!("Ids ({}) must match values ({})", ids.len(), values.len()),
                        ));
                    }

                    for (id, values) in ids.iter().zip(values) {
                        insert_values(db, id, values, &self.amend, &mut result)?;
                    }
                }
            },
            QueryIds::Search(search_query) => {
                let db_ids = search_query.search(&db.read())?;

                match &self.values {
                    QueryValues::Single(values) => {
                        for db_id in db_ids {
                            insert_values_id(db, db_id, values, &self.amend, &mut result)?;
                        }
                    }
                    QueryValues::Multi(values) => {
                        if db_ids.len() != values.len() {
                            return Err(DbError::query(
                                DbErrorType::NotEnoughData,
                                format!(
                                    "Ids ({}) must match values ({})",
                                    db_ids.len(),
                                    values.len()
                                ),
                            ));
                        }

                        for (db_id, values) in db_ids.iter().zip(values) {
                            insert_values_id(db, *db_id, values, &self.amend, &mut result)?;
                        }
                    }
                }
            }
        }

        Ok(result)
    }
}

impl QueryMut for &InsertValuesQuery {
    fn process<Store: StorageData>(
        &self,
        db: &mut TransactionMut<Store>,
    ) -> Result<QueryResult, DbError> {
        (*self).process(db)
    }
}

fn insert_values<Store: StorageData>(
    db: &mut TransactionMut<Store>,
    id: &QueryId,
    values: &[DbKeyValue],
    amend: &Amend,
    result: &mut QueryResult,
) -> Result<(), DbError> {
    match db.db_id(id) {
        Ok(db_id) => insert_values_id(db, db_id, values, amend, result),
        Err(e) => match id {
            QueryId::Id(id) => {
                if id.0 == 0 {
                    insert_values_new(db, None, values, amend, result)
                } else {
                    Err(e)
                }
            }
            QueryId::Alias(alias) => insert_values_new(db, Some(alias), values, amend, result),
        },
    }
}

fn insert_values_new<Store: StorageData>(
    db: &mut TransactionMut<Store>,
    alias: Option<&String>,
    values: &[DbKeyValue],
    amend: &Amend,
    result: &mut QueryResult,
) -> Result<(), DbError> {
    if matches!(amend, Amend::Remove | Amend::RemoveBitwise(_)) {
        return Err(DbError::query(
            DbErrorType::NotAllowed,
            "Cannot amend-remove on a new element.".to_string(),
        ));
    }

    let db_id = db.insert_node()?;

    if let Some(alias) = alias {
        db.insert_alias(db_id, alias)?;
    }

    db.reserve_key_value_capacity(db_id, values.len() as u64)?;

    for key_value in values {
        db.insert_key_value(db_id, key_value)?;
    }

    result.result += values.len() as u64;
    result.elements.push(db.element(db_id, vec![])?);

    Ok(())
}

fn insert_values_id<Store: StorageData>(
    db: &mut TransactionMut<Store>,
    db_id: DbId,
    values: &[DbKeyValue],
    amend: &Amend,
    result: &mut QueryResult,
) -> Result<(), DbError> {
    if !matches!(amend, Amend::Remove | Amend::RemoveBitwise(_)) {
        db.reserve_key_value_capacity(db_id, values.len() as u64)?;
    }

    match amend {
        Amend::None => {
            for key_value in values {
                db.insert_or_replace_key_value(db_id, key_value)?;
                result.result += 1;
            }
        }
        _ => {
            for key_value in values {
                if db.amend_key_value(db_id, key_value, amend)? {
                    result.result += 1;
                }
            }
        }
    }

    Ok(())
}

impl SearchQueryBuilder for InsertValuesQuery {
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
    use crate::BitwiseOp;
    use crate::DbValue;
    use crate::QueryBuilder;
    use crate::query::test_helpers::*;

    fn kv(key: &str, value: impl Into<DbValue>) -> DbKeyValue {
        DbKeyValue {
            key: key.into(),
            value: value.into(),
        }
    }

    fn insert(ids: impl Into<QueryIds>, values: QueryValues, amend: Amend) -> InsertValuesQuery {
        InsertValuesQuery {
            ids: ids.into(),
            values,
            amend,
        }
    }

    fn single(values: Vec<DbKeyValue>) -> QueryValues {
        QueryValues::Single(values)
    }

    fn nodes() -> SearchQuery {
        QueryBuilder::search().elements().where_().node().query()
    }

    fn values_of(db: &TestDb, id: impl Into<QueryId>) -> Vec<DbKeyValue> {
        db.exec(
            QueryBuilder::select()
                .values(Vec::<DbValue>::new())
                .ids(id)
                .query(),
        )
        .unwrap()
        .elements
        .remove(0)
        .values
    }

    fn value_of(db: &TestDb, id: impl Into<QueryId>, key: &str) -> DbValue {
        db.exec(QueryBuilder::select().values(key).ids(id).query())
            .unwrap()
            .elements
            .remove(0)
            .values
            .remove(0)
            .value
    }

    fn amended(
        existing: impl Into<DbValue>,
        amend: Amend,
        value: impl Into<DbValue>,
    ) -> Result<DbValue, DbError> {
        let db = graph();
        db.exec_mut(insert(1, single(vec![kv("m", existing)]), Amend::None))
            .unwrap();
        db.exec_mut(insert(1, single(vec![kv("m", value)]), amend))?;
        Ok(value_of(&db, 1, "m"))
    }

    mod insert_values_query {
        use super::*;

        #[test]
        fn insert_values_query_should_clone_compare_and_debug_print() {
            let base = insert(1, single(vec![kv("k", 1)]), Amend::None);

            derives(
                base.clone(),
                insert(1, single(vec![kv("k", 1)]), Amend::Add),
            );
            derives(
                base.clone(),
                insert(2, single(vec![kv("k", 1)]), Amend::None),
            );
            derives(
                base,
                insert(nodes(), QueryValues::Multi(vec![vec![]]), Amend::None),
            );
        }

        #[cfg(feature = "derive")]
        #[test]
        fn insert_values_query_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&insert(1, single(vec![kv("k", 1)]), Amend::None));
            agdb_round_trip(&insert(
                nodes(),
                QueryValues::Multi(vec![vec![kv("k", 1)]]),
                Amend::Add,
            ));
            agdb_round_trip(&insert(
                1,
                single(vec![]),
                Amend::RemoveBitwise(BitwiseOp::Xor),
            ));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_values_query_should_round_trip_through_serde() {
            serde_round_trip(&insert(
                1,
                single(vec![kv("k", 1)]),
                Amend::AddBitwise(BitwiseOp::Or),
            ));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_values_query_default_amend_should_be_omitted_from_serde() {
            let none = serde_round_trip(&insert(1, single(vec![]), Amend::None));
            let add = serde_round_trip(&insert(1, single(vec![]), Amend::Add));

            assert!(!none.contains("amend"));
            assert!(add.contains(r#""amend":"Add""#));
        }

        #[cfg(feature = "serde")]
        #[test]
        fn insert_values_query_without_amend_should_deserialize_to_none() {
            let json = serde_round_trip(&insert(1, single(vec![]), Amend::None));

            let query: InsertValuesQuery = serde_json::from_str(&json).unwrap();

            assert_eq!(query.amend, Amend::None);
        }

        mod query_mut {
            use super::*;

            mod process {
                use super::*;

                #[test]
                fn process_should_survive_read_faults() {
                    let one = single(vec![kv("k", 5)]);
                    let multi = QueryValues::Multi(vec![vec![kv("k", 1)], vec![kv("n", 2)]]);
                    let found = QueryBuilder::search().elements().where_().node().query();
                    let three =
                        QueryValues::Multi(vec![vec![kv("k", 1)], vec![], vec![kv("n", 2)]]);

                    for q in [
                        insert(vec![1, 2], one.clone(), Amend::None),
                        insert(vec![1, 2], multi, Amend::None),
                        insert("new", one.clone(), Amend::None),
                        insert(0, one.clone(), Amend::None),
                        insert(vec![1, 2], one.clone(), Amend::Add),
                        insert(1, one.clone(), Amend::Remove),
                        insert(found.clone(), one, Amend::None),
                        insert(found, three, Amend::None),
                    ] {
                        assert_exec_mut_survives_read_faults(q);
                    }
                }

                #[test]
                fn process_single_values_should_apply_to_every_id() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(
                            vec![1, 3],
                            single(vec![kv("x", 5), kv("y", 6)]),
                            Amend::None,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 4);
                    assert!(result.elements.is_empty());
                    assert_eq!(values_of(&db, 3), vec![kv("x", 5), kv("y", 6)]);
                    assert_eq!(value_of(&db, 1, "x"), 5.into());
                }

                #[test]
                fn process_by_reference_should_insert_values() {
                    let db = graph();
                    let query = insert(1, single(vec![kv("x", 5)]), Amend::None);

                    let result = db.exec_mut(&query).unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(value_of(&db, 1, "x"), 5.into());
                }

                #[test]
                fn process_multi_values_should_apply_per_id() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(
                            vec!["a", "b"],
                            QueryValues::Multi(vec![
                                vec![kv("x", 1)],
                                vec![kv("x", 2), kv("y", 3)],
                            ]),
                            Amend::None,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert_eq!(value_of(&db, 1, "x"), 1.into());
                    assert_eq!(value_of(&db, 2, "y"), 3.into());
                }

                #[test]
                fn process_existing_key_should_be_replaced() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(1, single(vec![kv("k", "new")]), Amend::None))
                        .unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(values_of(&db, 1), vec![kv("k", "new")]);
                }

                #[test]
                fn process_values_of_edges_should_be_set() {
                    let db = graph();

                    db.exec_mut(insert(vec![-1, -3], single(vec![kv("w", 7)]), Amend::None))
                        .unwrap();

                    assert_eq!(values_of(&db, -1), vec![kv("w", 7)]);
                    assert_eq!(values_of(&db, -3), vec![kv("w", 7)]);
                }

                #[test]
                fn process_empty_values_should_change_nothing() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db
                        .exec_mut(insert(vec![1, 2], single(vec![]), Amend::None))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_id_zero_should_insert_a_new_node() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(0, single(vec![kv("n", 1), kv("m", 2)]), Amend::None))
                        .unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(ids(&result), vec![4]);
                    assert_eq!(values_of(&db, 4), vec![kv("n", 1), kv("m", 2)]);
                }

                #[test]
                fn process_missing_alias_should_insert_a_new_aliased_node() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(
                            vec!["new1", "new2"],
                            QueryValues::Multi(vec![vec![kv("n", 1)], vec![]]),
                            Amend::None,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(ids(&result), vec![4, 5]);
                    assert_eq!(value_of(&db, "new1", "n"), 1.into());
                    assert!(values_of(&db, "new2").is_empty());
                }

                #[test]
                fn process_missing_alias_with_add_should_insert_a_new_node() {
                    let db = graph();

                    db.exec_mut(insert("new", single(vec![kv("n", 1)]), Amend::Add))
                        .unwrap();

                    assert_eq!(value_of(&db, "new", "n"), 1.into());
                }

                #[test]
                fn process_missing_id_should_fail() {
                    let db = graph();

                    assert_fails_cleanly(
                        &db,
                        insert(vec![1, 99], single(vec![kv("n", 1)]), Amend::None),
                        DbErrorType::NotFound,
                    );
                    assert_fails_cleanly(
                        &db,
                        insert(-99, single(vec![kv("n", 1)]), Amend::None),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_new_element_with_remove_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        insert("new", single(vec![kv("n", 1)]), Amend::Remove),
                        DbErrorType::NotAllowed,
                    );
                    let bitwise = assert_fails_cleanly(
                        &db,
                        insert(
                            0,
                            single(vec![kv("n", 1)]),
                            Amend::RemoveBitwise(BitwiseOp::And),
                        ),
                        DbErrorType::NotAllowed,
                    );

                    assert_eq!(error.description, "Cannot amend-remove on a new element.");
                    assert_eq!(bitwise.description, error.description);
                }

                #[test]
                fn process_multi_values_of_other_length_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        insert(vec![1, 2], QueryValues::Multi(vec![vec![]]), Amend::None),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Ids (2) must match values (1)");
                }

                #[test]
                fn process_search_should_apply_single_values_to_found_elements() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(nodes(), single(vec![kv("s", 1)]), Amend::None))
                        .unwrap();

                    assert_eq!(result.result, 3);
                    assert!(result.elements.is_empty());
                    for id in 1..=3 {
                        assert_eq!(value_of(&db, id, "s"), 1.into(), "id: {id}");
                    }
                }

                #[test]
                fn process_search_with_multi_values_should_apply_per_found_element() {
                    let db = graph();

                    db.exec_mut(insert(
                        nodes(),
                        QueryValues::Multi(vec![
                            vec![kv("s", 1)],
                            vec![kv("s", 2)],
                            vec![kv("s", 3)],
                        ]),
                        Amend::None,
                    ))
                    .unwrap();

                    assert_eq!(value_of(&db, 1, "s"), 1.into());
                    assert_eq!(value_of(&db, 2, "s"), 2.into());
                    assert_eq!(value_of(&db, 3, "s"), 3.into());
                }

                #[test]
                fn process_search_with_multi_values_of_other_length_should_fail() {
                    let db = graph();

                    let error = assert_fails_cleanly(
                        &db,
                        insert(nodes(), QueryValues::Multi(vec![vec![]]), Amend::None),
                        DbErrorType::NotEnoughData,
                    );

                    assert_eq!(error.description, "Ids (3) must match values (1)");
                }

                #[test]
                fn process_search_of_nothing_should_change_nothing() {
                    let db = graph();
                    let mut none = nodes();
                    none.limit = 0;
                    none.offset = 100;

                    let result = db
                        .exec_mut(insert(none, single(vec![kv("s", 1)]), Amend::None))
                        .unwrap();

                    assert_eq!(result.result, 0);
                }

                #[test]
                fn process_failing_search_should_fail() {
                    let db = graph();
                    let search = QueryBuilder::search().from("missing").query();

                    assert_fails_cleanly(
                        &db,
                        insert(search, single(vec![kv("s", 1)]), Amend::None),
                        DbErrorType::NotFound,
                    );
                }

                #[test]
                fn process_add_should_increment_numbers() {
                    assert_eq!(amended(5, Amend::Add, 3).unwrap(), 8.into());
                    assert_eq!(amended(5_u64, Amend::Add, 3_u64).unwrap(), 8_u64.into());
                    assert_eq!(amended(1.5, Amend::Add, 2.0).unwrap(), 3.5.into());
                    assert_eq!(amended(5, Amend::Add, -9).unwrap(), (-4).into());
                }

                #[test]
                fn process_add_should_concatenate_and_extend() {
                    assert_eq!(amended("ab", Amend::Add, "cd").unwrap(), "abcd".into());
                    assert_eq!(
                        amended(vec![1_u8], Amend::Add, vec![2_u8, 3]).unwrap(),
                        vec![1_u8, 2, 3].into()
                    );
                    assert_eq!(
                        amended(vec![1_i64], Amend::Add, vec![2_i64]).unwrap(),
                        vec![1_i64, 2].into()
                    );
                    assert_eq!(
                        amended(vec![1_i64], Amend::Add, 2_i64).unwrap(),
                        vec![1_i64, 2].into()
                    );
                }

                #[test]
                fn process_remove_should_decrement_and_delete() {
                    assert_eq!(amended(5, Amend::Remove, 3).unwrap(), 2.into());
                    assert_eq!(
                        amended("abcabc", Amend::Remove, "b").unwrap(),
                        "acac".into()
                    );
                    assert_eq!(
                        amended(vec![1_i64, 2, 1], Amend::Remove, 1_i64).unwrap(),
                        vec![2_i64, 1].into()
                    );
                    assert_eq!(
                        amended(vec![1_i64, 2, 1], Amend::Remove, vec![1_i64, 2]).unwrap(),
                        vec![1_i64].into()
                    );
                }

                #[test]
                fn process_remove_from_bytes_should_fail() {
                    let error = amended(vec![1_u8], Amend::Remove, vec![1_u8]).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::TypeError);
                }

                #[test]
                fn process_add_of_mismatched_types_should_fail() {
                    assert_eq!(
                        amended(5, Amend::Add, "x").unwrap_err().ty,
                        DbErrorType::TypeError
                    );
                    assert_eq!(
                        amended("a", Amend::Add, 1).unwrap_err().ty,
                        DbErrorType::TypeError
                    );
                }

                #[test]
                fn process_bitwise_should_combine_integers() {
                    assert_eq!(
                        amended(0b1100_i64, Amend::AddBitwise(BitwiseOp::And), 0b1010_i64).unwrap(),
                        0b1000_i64.into()
                    );
                    assert_eq!(
                        amended(0b1100_i64, Amend::AddBitwise(BitwiseOp::Or), 0b1010_i64).unwrap(),
                        0b1110_i64.into()
                    );
                    assert_eq!(
                        amended(0b1100_i64, Amend::AddBitwise(BitwiseOp::Xor), 0b1010_i64).unwrap(),
                        0b0110_i64.into()
                    );
                    assert_eq!(
                        amended(0b1100_u64, Amend::RemoveBitwise(BitwiseOp::And), 0b1010_u64)
                            .unwrap(),
                        0b1000_u64.into()
                    );
                }

                #[test]
                fn process_add_to_missing_key_should_insert_and_count() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(1, single(vec![kv("new", 4)]), Amend::Add))
                        .unwrap();
                    let bitwise = db
                        .exec_mut(insert(
                            1,
                            single(vec![kv("bit", 4)]),
                            Amend::AddBitwise(BitwiseOp::Or),
                        ))
                        .unwrap();

                    assert_eq!(result.result, 1);
                    assert_eq!(bitwise.result, 1);
                    assert_eq!(value_of(&db, 1, "new"), 4.into());
                    assert_eq!(value_of(&db, 1, "bit"), 4.into());
                }

                #[test]
                fn process_remove_from_missing_key_should_be_a_no_op() {
                    let db = graph();
                    let before = snapshot(&db);

                    let result = db
                        .exec_mut(insert(1, single(vec![kv("new", 4)]), Amend::Remove))
                        .unwrap();
                    let bitwise = db
                        .exec_mut(insert(
                            1,
                            single(vec![kv("new", 4)]),
                            Amend::RemoveBitwise(BitwiseOp::Xor),
                        ))
                        .unwrap();

                    assert_eq!(result.result, 0);
                    assert_eq!(bitwise.result, 0);
                    assert_eq!(snapshot(&db), before);
                }

                #[test]
                fn process_amend_with_search_should_amend_every_found_element() {
                    let db = graph();

                    let result = db
                        .exec_mut(insert(
                            QueryBuilder::search()
                                .elements()
                                .where_()
                                .node()
                                .and()
                                .keys("k")
                                .query(),
                            single(vec![kv("k", 10)]),
                            Amend::Add,
                        ))
                        .unwrap();

                    assert_eq!(result.result, 2);
                    assert_eq!(value_of(&db, 1, "k"), 11.into());
                    assert_eq!(value_of(&db, 2, "k"), 12.into());
                }

                #[test]
                fn process_amend_with_multi_values_should_amend_per_id() {
                    let db = graph();

                    db.exec_mut(insert(
                        vec![1, 2],
                        QueryValues::Multi(vec![vec![kv("k", 100)], vec![kv("k", 200)]]),
                        Amend::Add,
                    ))
                    .unwrap();

                    assert_eq!(value_of(&db, 1, "k"), 101.into());
                    assert_eq!(value_of(&db, 2, "k"), 202.into());
                }

                #[test]
                fn process_should_roll_back() {
                    let db = graph();

                    assert_rolls_back(
                        &db,
                        insert(vec![1, 2], single(vec![kv("x", 1)]), Amend::None),
                    );
                    assert_rolls_back(
                        &db,
                        insert("brand_new", single(vec![kv("x", 1)]), Amend::None),
                    );
                    assert_rolls_back(&db, insert(1, single(vec![kv("k", 1)]), Amend::Add));
                    assert_rolls_back(
                        &db,
                        insert(nodes(), single(vec![kv("k", 1)]), Amend::Remove),
                    );
                }
            }
        }

        mod search_query_builder {
            use super::*;

            mod search_mut {
                use super::*;

                #[test]
                fn search_mut_should_give_access_to_the_search() {
                    let mut query = insert(nodes(), single(vec![]), Amend::None);

                    query.search_mut().limit = 3;

                    assert_eq!(
                        query.ids,
                        QueryIds::Search(SearchQuery {
                            limit: 3,
                            ..nodes()
                        })
                    );
                }

                #[test]
                #[should_panic(expected = "Expected search query")]
                fn search_mut_without_search_should_panic() {
                    insert(1, single(vec![]), Amend::None).search_mut();
                }
            }
        }
    }
}
