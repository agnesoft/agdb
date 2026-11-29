use crate::DbKeyValue;
use crate::DbType;

/// Helper type distinguishing uniform (`Single`) values
/// and multiple (`Multi`) values in database queries.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
#[derive(Clone, Debug, PartialEq)]
pub enum QueryValues {
    /// Single list of properties (key-value pairs)
    /// to be applied to all elements in a query.
    Single(Vec<DbKeyValue>),

    /// List of lists of properties (key-value pairs)
    /// to be applied to all elements in a query. There
    /// must be as many lists of properties as ids
    /// in a query.
    Multi(Vec<Vec<DbKeyValue>>),
}

/// Convenient wrapper for the [`QueryBuilder`] to
/// allow properties conversions. Represents `QueryValues::Single`.
pub struct SingleValues(pub Vec<DbKeyValue>);

/// Convenient wrapper for the [`QueryBuilder`] to
/// allow properties conversions. Represents `QueryValues::Multi`.
pub struct MultiValues(pub Vec<Vec<DbKeyValue>>);

impl From<Vec<DbKeyValue>> for SingleValues {
    fn from(values: Vec<DbKeyValue>) -> Self {
        SingleValues(values)
    }
}

impl From<&Vec<DbKeyValue>> for SingleValues {
    fn from(values: &Vec<DbKeyValue>) -> Self {
        SingleValues(values.clone())
    }
}

impl From<&[DbKeyValue]> for SingleValues {
    fn from(values: &[DbKeyValue]) -> Self {
        SingleValues(values.to_vec())
    }
}

impl<const N: usize> From<[DbKeyValue; N]> for SingleValues {
    fn from(values: [DbKeyValue; N]) -> Self {
        SingleValues(values.to_vec())
    }
}

impl<T: DbType> From<T> for SingleValues {
    fn from(value: T) -> Self {
        SingleValues(value.to_db_values())
    }
}

impl From<Vec<Vec<DbKeyValue>>> for MultiValues {
    fn from(values: Vec<Vec<DbKeyValue>>) -> Self {
        MultiValues(values)
    }
}

impl From<&Vec<Vec<DbKeyValue>>> for MultiValues {
    fn from(values: &Vec<Vec<DbKeyValue>>) -> Self {
        MultiValues(values.clone())
    }
}

impl From<Vec<&[DbKeyValue]>> for MultiValues {
    fn from(values: Vec<&[DbKeyValue]>) -> Self {
        MultiValues(values.into_iter().map(|v| v.to_vec()).collect())
    }
}

impl From<&Vec<&[DbKeyValue]>> for MultiValues {
    fn from(values: &Vec<&[DbKeyValue]>) -> Self {
        MultiValues(values.iter().map(|v| v.to_vec()).collect())
    }
}

impl From<&[Vec<DbKeyValue>]> for MultiValues {
    fn from(values: &[Vec<DbKeyValue>]) -> Self {
        MultiValues(values.to_vec())
    }
}

impl From<&[&[DbKeyValue]]> for MultiValues {
    fn from(values: &[&[DbKeyValue]]) -> Self {
        MultiValues(values.iter().map(|v| v.to_vec()).collect())
    }
}

impl<const N: usize> From<[Vec<DbKeyValue>; N]> for MultiValues {
    fn from(values: [Vec<DbKeyValue>; N]) -> Self {
        MultiValues(values.into_iter().collect())
    }
}

impl<const N: usize> From<[&[DbKeyValue]; N]> for MultiValues {
    fn from(values: [&[DbKeyValue]; N]) -> Self {
        MultiValues(values.into_iter().map(|v| v.to_vec()).collect())
    }
}

impl<const N: usize, const N2: usize> From<[[DbKeyValue; N2]; N]> for MultiValues {
    fn from(values: [[DbKeyValue; N2]; N]) -> Self {
        MultiValues(values.into_iter().map(|v| v.to_vec()).collect())
    }
}

impl<T: DbType> From<Vec<T>> for MultiValues {
    fn from(value: Vec<T>) -> Self {
        MultiValues(value.into_iter().map(|v| v.to_db_values()).collect())
    }
}

impl<T: DbType> From<T> for MultiValues {
    fn from(value: T) -> Self {
        MultiValues(vec![value.to_db_values()])
    }
}

impl<T: DbType> From<&[T]> for MultiValues {
    fn from(value: &[T]) -> Self {
        MultiValues(value.iter().map(|v| v.to_db_values()).collect())
    }
}

impl<T: DbType, const N: usize> From<[T; N]> for MultiValues {
    fn from(value: [T; N]) -> Self {
        MultiValues(value.iter().map(|v| v.to_db_values()).collect())
    }
}

impl<T: DbType> From<&Vec<T>> for MultiValues {
    fn from(value: &Vec<T>) -> Self {
        MultiValues(value.iter().map(|v| v.to_db_values()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DbElement;
    use crate::DbId;

    struct S {
        k: i64,
    }

    impl DbType for S {
        type ValueType = S;

        fn db_id(&self) -> Option<crate::QueryId> {
            None
        }

        fn db_keys() -> Vec<crate::DbValue> {
            vec!["k".into()]
        }

        fn from_db_element(element: &DbElement) -> Result<Self::ValueType, crate::DbError> {
            Ok(Self {
                k: element.values[0].value.to_i64()?,
            })
        }

        fn to_db_values(&self) -> Vec<DbKeyValue> {
            vec![("k", self.k).into()]
        }
    }

    fn kv(v: i64) -> Vec<DbKeyValue> {
        vec![("k", v).into()]
    }

    mod query_values {
        use super::*;

        #[test]
        #[allow(clippy::redundant_clone)]
        fn query_values_clone_should_equal_original() {
            let single = QueryValues::Single(kv(1));
            let multi = QueryValues::Multi(vec![kv(1), kv(2)]);

            assert_eq!(single.clone(), single);
            assert_eq!(multi.clone(), multi);
        }

        #[test]
        fn query_values_should_compare_by_variant_and_content() {
            assert_ne!(QueryValues::Single(kv(1)), QueryValues::Single(kv(2)));
            assert_ne!(QueryValues::Single(kv(1)), QueryValues::Multi(vec![kv(1)]));
            assert_ne!(QueryValues::Single(vec![]), QueryValues::Multi(vec![]));
        }

        #[test]
        fn query_values_should_debug_print_the_variant() {
            assert!(format!("{:?}", QueryValues::Single(vec![])).starts_with("Single("));
            assert!(format!("{:?}", QueryValues::Multi(vec![])).starts_with("Multi("));
        }
    }

    mod single_values {
        use super::*;

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_key_values_should_keep_them() {
                    assert_eq!(SingleValues::from(kv(1)).0, kv(1));
                    assert_eq!(SingleValues::from(&kv(1)).0, kv(1));
                    assert_eq!(SingleValues::from(kv(1).as_slice()).0, kv(1));
                    assert_eq!(SingleValues::from([("k", 1).into()]).0, kv(1));
                }

                #[test]
                fn from_empty_key_values_should_be_empty() {
                    let empty: [DbKeyValue; 0] = [];
                    let empty_slice: &[DbKeyValue] = &[];

                    assert!(SingleValues::from(Vec::new()).0.is_empty());
                    assert!(SingleValues::from(empty_slice.to_vec()).0.is_empty());
                    assert!(SingleValues::from(empty).0.is_empty());
                    assert!(SingleValues::from(empty_slice).0.is_empty());
                }

                #[test]
                fn from_db_type_should_use_its_values() {
                    let s = S { k: 3 };

                    assert_eq!(SingleValues::from(S { k: 3 }).0, kv(3));
                    assert_eq!(s.db_id(), None);
                    assert_eq!(S::db_keys(), vec!["k".into()]);
                    assert_eq!(
                        S::from_db_element(&DbElement {
                            id: DbId::default(),
                            from: DbId::default(),
                            to: DbId::default(),
                            values: kv(3),
                        })
                        .unwrap()
                        .k,
                        3
                    );
                }

                #[test]
                fn from_db_type_with_a_non_integer_value_should_fail() {
                    let element = DbElement {
                        id: DbId::default(),
                        from: DbId::default(),
                        to: DbId::default(),
                        values: vec![("k", "text").into()],
                    };

                    assert!(S::from_db_element(&element).is_err());
                }
            }
        }
    }

    mod multi_values {
        use super::*;

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_key_value_lists_should_keep_them() {
                    let expected = vec![kv(1), kv(2)];
                    let slices = [kv(1), kv(2)];
                    let refs: Vec<&[DbKeyValue]> = slices.iter().map(|v| v.as_slice()).collect();

                    assert_eq!(MultiValues::from(expected.clone()).0, expected);
                    assert_eq!(MultiValues::from(&expected).0, expected);
                    assert_eq!(MultiValues::from(refs.clone()).0, expected);
                    assert_eq!(MultiValues::from(&refs).0, expected);
                    assert_eq!(MultiValues::from(expected.as_slice()).0, expected);
                    assert_eq!(MultiValues::from(refs.as_slice()).0, expected);
                    assert_eq!(MultiValues::from([kv(1), kv(2)]).0, expected);
                    assert_eq!(MultiValues::from([refs[0], refs[1]]).0, expected);
                    assert_eq!(
                        MultiValues::from([[("k", 1).into()], [("k", 2).into()]]).0,
                        expected
                    );
                }

                #[test]
                fn from_empty_lists_should_be_empty() {
                    let empty: [Vec<DbKeyValue>; 0] = [];

                    assert!(
                        MultiValues::from(Vec::<Vec<DbKeyValue>>::new())
                            .0
                            .is_empty()
                    );
                    assert!(MultiValues::from(empty).0.is_empty());
                    assert!(MultiValues::from(Vec::<S>::new()).0.is_empty());
                }

                #[test]
                fn from_db_types_should_use_their_values() {
                    let expected = vec![kv(1), kv(2)];

                    assert_eq!(MultiValues::from(vec![S { k: 1 }, S { k: 2 }]).0, expected);
                    assert_eq!(MultiValues::from(&vec![S { k: 1 }, S { k: 2 }]).0, expected);
                    assert_eq!(
                        MultiValues::from([S { k: 1 }, S { k: 2 }].as_slice()).0,
                        expected
                    );
                    assert_eq!(MultiValues::from([S { k: 1 }, S { k: 2 }]).0, expected);
                    assert_eq!(MultiValues::from(S { k: 1 }).0, vec![kv(1)]);
                }
            }
        }
    }
}
