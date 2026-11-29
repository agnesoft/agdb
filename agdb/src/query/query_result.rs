use crate::DbError;
use crate::DbId;
use crate::DbType;
use crate::db::db_element::DbElement;

/// Universal database result. Successful
/// execution of a query will always yield
/// this type. The `result` field is a numerical
/// representation of the result while the
/// `elements` are the list of `DbElement`s
/// with database ids and properties (key-value pairs).
#[derive(Debug, Default, Eq, PartialOrd, Ord, PartialEq, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub struct QueryResult {
    /// Query result
    pub result: u64,

    /// List of elements yielded by the query
    /// possibly with a list of properties.
    pub elements: Vec<DbElement>,
}

impl QueryResult {
    /// Extracts the [`DbId`] of every element in the result.
    pub fn ids(&self) -> Vec<DbId> {
        self.elements.iter().map(|e| e.id).collect()
    }
}

impl<T: DbType<ValueType = T>> TryInto<Vec<T>> for QueryResult {
    type Error = DbError;

    fn try_into(self) -> Result<Vec<T>, Self::Error> {
        let mut result = Vec::with_capacity(self.elements.len());
        self.elements
            .iter()
            .try_for_each(|e| -> Result<(), DbError> {
                result.push(T::from_db_element(e)?);
                Ok(())
            })?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbKeyValue;
    use crate::QueryId;
    use crate::query::test_helpers::*;

    struct S {
        k: i64,
    }

    impl DbType for S {
        type ValueType = S;

        fn db_id(&self) -> Option<QueryId> {
            None
        }

        fn db_keys() -> Vec<crate::DbValue> {
            vec!["k".into()]
        }

        fn from_db_element(element: &DbElement) -> Result<Self::ValueType, DbError> {
            Ok(Self {
                k: element.values[0].value.to_i64()?,
            })
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![("k", self.k).into()]
        }
    }

    fn element(id: i64, values: Vec<DbKeyValue>) -> DbElement {
        DbElement {
            id: DbId(id),
            from: DbId(2),
            to: DbId(3),
            values,
        }
    }

    fn result() -> QueryResult {
        QueryResult {
            result: 2,
            elements: vec![element(1, vec![("k", 5).into()]), element(-2, vec![])],
        }
    }

    mod query_result {
        use super::*;

        #[test]
        fn query_result_should_clone_compare_order_and_debug_print() {
            let left = QueryResult::default();
            let right = QueryResult {
                result: 1,
                elements: vec![],
            };

            derives(result(), left.clone());
            assert!(left < right);
            assert_eq!(left.cmp(&left), std::cmp::Ordering::Equal);
            assert_eq!(left.cmp(&right), std::cmp::Ordering::Less);
            assert_eq!(right.partial_cmp(&left), Some(std::cmp::Ordering::Greater));
            assert!(format!("{left:?}").starts_with("QueryResult { result: 0"));
        }

        #[test]
        fn query_result_should_order_by_result_then_elements() {
            let left = QueryResult {
                result: 1,
                elements: vec![element(1, vec![])],
            };
            let right = QueryResult {
                result: 1,
                elements: vec![element(2, vec![])],
            };

            assert!(left < right);
        }

        #[test]
        fn query_result_default_should_be_empty() {
            let result = QueryResult::default();

            assert_eq!(result.result, 0);
            assert!(result.elements.is_empty());
        }

        #[cfg(feature = "derive")]
        #[test]
        fn query_result_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&QueryResult::default());
            agdb_round_trip(&result());
            agdb_round_trip(&QueryResult {
                result: u64::MAX,
                elements: vec![element(i64::MIN, vec![("key", vec![1_u8, 2]).into()])],
            });
        }

        #[cfg(feature = "derive")]
        #[test]
        fn query_result_deserialize_truncated_bytes_should_fail() {
            let bytes = crate::AgdbSerialize::serialize(&result());

            assert!(<QueryResult as crate::AgdbSerialize>::deserialize(&bytes[..4]).is_err());
            assert!(<QueryResult as crate::AgdbSerialize>::deserialize(&[]).is_err());
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_result_should_round_trip_through_serde() {
            serde_round_trip(&QueryResult::default());
            serde_round_trip(&result());
        }

        #[test]
        fn query_result_test_type_should_describe_itself() {
            let value = S { k: 3 };

            assert_eq!(value.db_id(), None);
            assert_eq!(S::db_keys(), vec!["k".into()]);
            assert_eq!(value.to_db_values(), vec![("k", 3).into()]);
        }

        mod ids {
            use super::*;

            #[test]
            fn ids_should_list_element_ids_in_order() {
                assert_eq!(result().ids(), vec![DbId(1), DbId(-2)]);
            }

            #[test]
            fn ids_empty_should_be_empty() {
                assert_eq!(QueryResult::default().ids(), vec![]);
            }

            #[test]
            fn ids_should_ignore_result_count() {
                let mut result = result();
                result.result = 99;

                assert_eq!(result.ids().len(), 2);
            }
        }

        mod try_into {
            use super::*;

            #[test]
            fn try_into_should_convert_each_element() {
                let result = QueryResult {
                    result: 2,
                    elements: vec![
                        element(1, vec![("k", 1).into()]),
                        element(2, vec![("k", i64::MIN).into()]),
                    ],
                };

                let values: Vec<S> = result.try_into().unwrap();

                assert_eq!(
                    values.iter().map(|s| s.k).collect::<Vec<_>>(),
                    vec![1, i64::MIN]
                );
            }

            #[test]
            fn try_into_empty_should_be_empty() {
                let values: Vec<S> = QueryResult::default().try_into().unwrap();

                assert!(values.is_empty());
            }

            #[test]
            fn try_into_failed_element_should_fail() {
                let result = QueryResult {
                    result: 2,
                    elements: vec![
                        element(1, vec![("k", 1).into()]),
                        element(2, vec![("k", "text").into()]),
                    ],
                };

                let values: Result<Vec<S>, DbError> = result.try_into();

                assert!(values.is_err());
            }
        }
    }
}
