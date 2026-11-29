use crate::DbValue;

/// Database key-value pair (aka property) attached to
/// database elements. It can be constructed from a
/// tuple of types that are convertible to `DbValue`
/// or from a bare key which makes it a label
/// (value `DbValue::None`).
#[derive(Clone, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub struct DbKeyValue {
    /// Key of the property
    pub key: DbValue,

    /// Value of the property
    pub value: DbValue,
}

impl<K, T> From<(K, T)> for DbKeyValue
where
    K: Into<DbValue>,
    T: Into<DbValue>,
{
    fn from(value: (K, T)) -> Self {
        DbKeyValue {
            key: value.0.into(),
            value: value.1.into(),
        }
    }
}

impl<K: Into<DbValue>> From<K> for DbKeyValue {
    fn from(key: K) -> Self {
        DbKeyValue {
            key: key.into(),
            value: DbValue::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    mod db_key_value {
        use super::*;

        #[test]
        fn db_key_value_default_should_use_default_values() {
            let kv = DbKeyValue::default();

            assert_eq!(kv.key, DbValue::default());
            assert_eq!(kv.value, DbValue::default());
        }

        #[test]
        fn db_key_value_debug_should_show_key_and_value() {
            assert_eq!(
                format!("{:?}", DbKeyValue::from(("k", 1))),
                "DbKeyValue { key: String(\"k\"), value: I64(1) }"
            );
        }

        #[test]
        #[allow(clippy::redundant_clone)]
        fn db_key_value_clone_should_equal_original() {
            let kv = DbKeyValue::from(("k", vec![1_i64, 2]));

            assert_eq!(kv.clone(), kv);
        }

        #[test]
        fn db_key_value_eq_should_compare_key_and_value() {
            let base = DbKeyValue::from((1, 2));

            assert_eq!(base, DbKeyValue::from((1, 2)));
            assert_ne!(base, DbKeyValue::from((2, 2)));
            assert_ne!(base, DbKeyValue::from((1, 3)));
            assert_ne!(base, DbKeyValue::from((1, "2")));
        }

        #[test]
        fn db_key_value_ord_should_compare_key_before_value() {
            assert_eq!(
                DbKeyValue::from((0, 0)).cmp(&DbKeyValue::from((0, 0))),
                Ordering::Equal
            );
            assert!(DbKeyValue::from((0, 9)) < DbKeyValue::from((1, 0)));
            assert!(DbKeyValue::from((1, 0)) < DbKeyValue::from((1, 1)));
            assert!(DbKeyValue::from((1, 0)) < DbKeyValue::from(1));
        }

        #[test]
        fn db_key_value_partial_ord_should_sort_pairs() {
            let mut pairs = vec![
                DbKeyValue::from((2, 1)),
                DbKeyValue::from((1, 2)),
                DbKeyValue::from((1, 1)),
            ];

            pairs.sort();

            assert_eq!(
                pairs,
                vec![
                    DbKeyValue::from((1, 1)),
                    DbKeyValue::from((1, 2)),
                    DbKeyValue::from((2, 1))
                ]
            );
            assert!(DbKeyValue::from((0, 0)) <= DbKeyValue::from((0, 0)));
        }

        #[test]
        fn db_key_value_serialize_should_round_trip_and_fail_on_truncated_bytes() {
            use crate::AgdbSerialize;

            let original = DbKeyValue::from(("key", vec![1_i64, 2]));
            let bytes = AgdbSerialize::serialize(&original);

            assert_eq!(
                bytes.len() as u64,
                AgdbSerialize::serialized_size(&original)
            );
            assert_eq!(
                <DbKeyValue as AgdbSerialize>::deserialize(&bytes).unwrap(),
                original
            );

            for len in 0..bytes.len() {
                assert!(
                    <DbKeyValue as AgdbSerialize>::deserialize(&bytes[..len]).is_err(),
                    "len {len}"
                );
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_key_should_make_label() {
                    // WHEN
                    let labels: [DbKeyValue; 3] = ["label".into(), 1.into(), DbValue::None.into()];

                    // THEN
                    assert_eq!(
                        labels,
                        [
                            DbKeyValue {
                                key: "label".into(),
                                value: DbValue::None,
                            },
                            DbKeyValue {
                                key: 1.into(),
                                value: DbValue::None,
                            },
                            DbKeyValue {
                                key: DbValue::None,
                                value: DbValue::None,
                            },
                        ]
                    );
                }

                #[test]
                fn from_key_and_value_should_keep_value() {
                    // WHEN
                    let kv: DbKeyValue = ("key", 1).into();

                    // THEN
                    assert_eq!(
                        kv,
                        DbKeyValue {
                            key: "key".into(),
                            value: 1.into(),
                        }
                    );
                }

                #[test]
                fn from_pair_should_convert_every_value_kind() {
                    let pairs: Vec<DbKeyValue> = vec![
                        (1_i64, 2_u64).into(),
                        ("k", 1.5_f64).into(),
                        ("k", true).into(),
                        ("k", vec![1_u8]).into(),
                        ("k", DbValue::None).into(),
                    ];

                    assert_eq!(pairs[0].value, DbValue::U64(2));
                    assert_eq!(pairs[1].value, DbValue::F64(1.5.into()));
                    assert_eq!(pairs[2].value, DbValue::U64(1));
                    assert_eq!(pairs[3].value, DbValue::Bytes(vec![1]));
                    assert_eq!(pairs[4].value, DbValue::None);
                }
            }
        }
    }
}
