use crate::DbValue;

/// Ordering for search queries
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub enum DbKeyOrder {
    /// Ascending order (from smallest)
    Asc(DbValue),

    /// Descending order (from largest)
    Desc(DbValue),
}

/// Newtype wrapper around `Vec<DbKeyOrder>` used for blanket `From` conversions
/// in order-by clauses.
pub struct DbKeyOrders(pub Vec<DbKeyOrder>);

impl From<Vec<DbKeyOrder>> for DbKeyOrders {
    fn from(orders: Vec<DbKeyOrder>) -> Self {
        Self(orders)
    }
}

impl From<&[DbKeyOrder]> for DbKeyOrders {
    fn from(orders: &[DbKeyOrder]) -> Self {
        Self(orders.to_vec())
    }
}

impl<const N: usize> From<[DbKeyOrder; N]> for DbKeyOrders {
    fn from(orders: [DbKeyOrder; N]) -> Self {
        Self(orders.to_vec())
    }
}

impl From<DbKeyOrder> for DbKeyOrders {
    fn from(value: DbKeyOrder) -> Self {
        Self(vec![value])
    }
}

impl From<&DbKeyOrder> for DbKeyOrders {
    fn from(value: &DbKeyOrder) -> Self {
        Self(vec![value.clone()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgdbSerialize;

    mod db_key_order {
        use super::*;

        #[test]
        fn db_key_order_debug_should_show_variant_and_key() {
            assert_eq!(
                format!("{:?}", DbKeyOrder::Asc("k".into())),
                "Asc(String(\"k\"))"
            );
            assert_eq!(format!("{:?}", DbKeyOrder::Desc(1.into())), "Desc(I64(1))");
        }

        #[test]
        #[allow(clippy::redundant_clone)]
        fn db_key_order_clone_should_equal_original() {
            for order in [DbKeyOrder::Asc(1.into()), DbKeyOrder::Desc("a".into())] {
                assert_eq!(order.clone(), order);
            }
        }

        #[test]
        fn db_key_order_eq_should_compare_direction_and_key() {
            assert_eq!(
                DbKeyOrder::Asc(DbValue::default()),
                DbKeyOrder::Asc(DbValue::default())
            );
            assert_ne!(DbKeyOrder::Asc(1.into()), DbKeyOrder::Desc(1.into()));
            assert_ne!(DbKeyOrder::Asc(1.into()), DbKeyOrder::Asc(2.into()));
            assert_ne!(DbKeyOrder::Asc(1.into()), DbKeyOrder::Asc("1".into()));
        }

        #[test]
        fn db_key_order_serialize_should_round_trip_every_variant() {
            for order in [
                DbKeyOrder::Asc(1.into()),
                DbKeyOrder::Desc(1.into()),
                DbKeyOrder::Asc("key".into()),
                DbKeyOrder::Desc(DbValue::default()),
                DbKeyOrder::Asc(vec![1_u64, 2].into()),
            ] {
                let serialized = order.serialize();

                assert_eq!(DbKeyOrder::deserialize(&serialized).unwrap(), order);
            }
        }

        #[test]
        fn db_key_order_serialize_should_differ_by_direction() {
            assert_ne!(
                DbKeyOrder::Asc(1.into()).serialize(),
                DbKeyOrder::Desc(1.into()).serialize()
            );
        }

        #[test]
        fn db_key_order_deserialize_should_fail_on_empty_and_truncated_bytes() {
            let serialized = DbKeyOrder::Asc("key".into()).serialize();

            assert!(DbKeyOrder::deserialize(&[]).is_err());

            for len in 0..serialized.len() {
                assert!(
                    DbKeyOrder::deserialize(&serialized[..len]).is_err(),
                    "len {len}"
                );
            }
        }

        #[test]
        fn db_key_order_deserialize_should_fail_on_unknown_variant() {
            let mut serialized = DbKeyOrder::Asc(1.into()).serialize();
            serialized[0] = 0xFF;

            assert!(DbKeyOrder::deserialize(&serialized).is_err());
        }
    }

    mod db_key_orders {
        use super::*;

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_vec_should_keep_order() {
                    let orders = DbKeyOrders::from(vec![
                        DbKeyOrder::Asc(1.into()),
                        DbKeyOrder::Desc(2.into()),
                    ]);

                    assert_eq!(
                        orders.0,
                        vec![DbKeyOrder::Asc(1.into()), DbKeyOrder::Desc(2.into())]
                    );
                }

                #[test]
                fn from_slice_should_copy_orders() {
                    let source = [DbKeyOrder::Asc(1.into()), DbKeyOrder::Desc(2.into())];

                    let orders = DbKeyOrders::from(source.as_slice());

                    assert_eq!(orders.0, source.to_vec());
                }

                #[test]
                fn from_array_should_keep_order() {
                    let orders =
                        DbKeyOrders::from([DbKeyOrder::Desc(2.into()), DbKeyOrder::Asc(1.into())]);

                    assert_eq!(
                        orders.0,
                        vec![DbKeyOrder::Desc(2.into()), DbKeyOrder::Asc(1.into())]
                    );
                }

                #[test]
                fn from_empty_collections_should_be_empty() {
                    assert!(DbKeyOrders::from(Vec::<DbKeyOrder>::new()).0.is_empty());
                    assert!(DbKeyOrders::from(&[][..]).0.is_empty());
                    assert!(DbKeyOrders::from([] as [DbKeyOrder; 0]).0.is_empty());
                }

                #[test]
                fn from_single_order_should_make_one_element() {
                    let order = DbKeyOrder::Asc(1.into());

                    assert_eq!(DbKeyOrders::from(order.clone()).0, vec![order.clone()]);
                    assert_eq!(DbKeyOrders::from(&order).0, vec![order]);
                }
            }
        }
    }
}
