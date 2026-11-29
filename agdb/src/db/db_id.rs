use crate::utilities::stable_hash::StableHash;

/// Database id is a wrapper around `i64`.
/// The id is an identifier of a database element
/// both nodes and edges. The positive ids represent nodes,
/// negative ids represent edges. The value of `0` is
/// logically invalid (there cannot be element with id 0) and a default.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Ord, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub struct DbId(pub i64);

impl StableHash for DbId {
    fn stable_hash(&self) -> u64 {
        self.0.stable_hash()
    }
}

impl DbId {
    /// Returns the absolute value of the id as a `u64` index
    /// (negates edge ids so they can be used as array offsets).
    pub fn as_index(&self) -> u64 {
        self.0.unsigned_abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::collections::HashSet;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hash;
    use std::hash::Hasher;

    fn hash_of(id: DbId) -> u64 {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        hasher.finish()
    }

    mod db_id {
        use super::*;

        #[test]
        fn db_id_default_should_be_invalid_zero() {
            assert_eq!(DbId::default(), DbId(0));
        }

        #[test]
        #[allow(clippy::clone_on_copy)]
        fn db_id_clone_should_equal_original() {
            let id = DbId(-7);

            assert_eq!(id.clone(), id);
        }

        #[test]
        fn db_id_copy_should_keep_original_usable() {
            let id = DbId(5);
            let copy = id;

            assert_eq!(id, copy);
        }

        #[test]
        fn db_id_debug_should_show_wrapped_value() {
            assert_eq!(format!("{:?}", DbId(-3)), "DbId(-3)");
        }

        #[test]
        fn db_id_eq_should_compare_wrapped_values() {
            assert_eq!(DbId(1), DbId(1));
            assert_ne!(DbId(1), DbId(-1));
            assert_ne!(DbId(0), DbId(1));
        }

        #[test]
        fn db_id_hash_should_be_equal_for_equal_ids() {
            assert_eq!(hash_of(DbId(1)), hash_of(DbId(1)));
            assert_ne!(hash_of(DbId(1)), hash_of(DbId(-1)));
        }

        #[test]
        fn db_id_hash_should_deduplicate_in_set() {
            let set: HashSet<DbId> = [DbId(1), DbId(1), DbId(-1), DbId(0)].into_iter().collect();

            assert_eq!(set.len(), 3);
        }

        #[test]
        fn db_id_ord_should_order_by_signed_value() {
            assert_eq!(DbId(1).cmp(&DbId(1)), Ordering::Equal);
            assert_eq!(DbId(-1).cmp(&DbId(1)), Ordering::Less);
            assert_eq!(DbId(i64::MAX).cmp(&DbId(i64::MIN)), Ordering::Greater);
        }

        #[test]
        fn db_id_partial_ord_should_sort_edges_before_nodes() {
            let mut ids = vec![DbId(3), DbId(0), DbId(-1), DbId(i64::MIN), DbId(i64::MAX)];

            ids.sort();

            assert_eq!(
                ids,
                vec![DbId(i64::MIN), DbId(-1), DbId(0), DbId(3), DbId(i64::MAX)]
            );
            assert_eq!(DbId(1).partial_cmp(&DbId(2)), Some(Ordering::Less));
        }

        #[test]
        fn db_id_serialize_should_round_trip_and_fail_on_truncated_bytes() {
            use crate::AgdbSerialize;

            for id in [0, 1, -1, i64::MAX, i64::MIN] {
                let bytes = AgdbSerialize::serialize(&DbId(id));

                assert_eq!(bytes, id.to_le_bytes());
                assert_eq!(AgdbSerialize::serialized_size(&DbId(id)), 8);
                assert_eq!(
                    <DbId as AgdbSerialize>::deserialize(&bytes).unwrap(),
                    DbId(id)
                );
                assert!(<DbId as AgdbSerialize>::deserialize(&bytes[..7]).is_err());
            }

            assert!(<DbId as AgdbSerialize>::deserialize(&[]).is_err());
        }

        mod as_index {
            use super::*;

            #[test]
            fn as_index_min_should_return_magnitude() {
                assert_eq!(DbId(i64::MIN).as_index(), 1 << 63);
            }

            #[test]
            fn as_index_should_return_absolute_value() {
                assert_eq!(DbId(0).as_index(), 0);
                assert_eq!(DbId(5).as_index(), 5);
                assert_eq!(DbId(-5).as_index(), 5);
                assert_eq!(DbId(i64::MAX).as_index(), i64::MAX as u64);
            }
        }

        mod stable_hash {
            use super::*;

            #[allow(clippy::module_inception)]
            mod stable_hash {
                use super::*;

                #[test]
                fn stable_hash_should_equal_hash_of_wrapped_value() {
                    for value in [0_i64, 1, -1, i64::MIN, i64::MAX] {
                        assert_eq!(DbId(value).stable_hash(), value.stable_hash());
                    }
                }
            }
        }
    }
}
