use crate::DbError;
use crate::utilities::serialize::Serialize;
use crate::utilities::stable_hash::StableHash;
use std::cmp::Ordering;
use std::hash::Hash;
use std::hash::Hasher;

/// Database float is a wrapper around `f64` to provide
/// functionality like comparison. The comparison is
/// using `total_cmp` standard library function. See its
/// [docs](https://doc.rust-lang.org/std/primitive.f64.html#method.total_cmp)
/// to understand how it handles NaNs and other edge cases
/// of floating point numbers.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DbF64(f64);

impl DbF64 {
    /// Extracts the underlying `f64` value.
    #[allow(clippy::wrong_self_convention)]
    pub fn to_f64(&self) -> f64 {
        self.0
    }
}

impl Eq for DbF64 {}

impl Hash for DbF64 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state)
    }
}

impl Ord for DbF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl PartialEq for DbF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}

impl PartialOrd for DbF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(std::cmp::Ord::cmp(self, other))
    }
}

impl From<f32> for DbF64 {
    fn from(value: f32) -> Self {
        DbF64(value.into())
    }
}

impl From<f64> for DbF64 {
    fn from(value: f64) -> Self {
        DbF64(value)
    }
}

impl Serialize for DbF64 {
    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (value, size) = f64::deserialize_from(bytes)?;
        Ok((DbF64::from(value), size))
    }

    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.0.serialize_into(bytes);
    }

    fn serialized_size(&self) -> u64 {
        self.0.serialized_size()
    }
}

impl StableHash for DbF64 {
    fn stable_hash(&self) -> u64 {
        self.0.to_bits().stable_hash()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::collections::hash_map::DefaultHasher;

    fn hash_of(value: DbF64) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    fn special_values() -> Vec<f64> {
        vec![
            f64::NEG_INFINITY,
            f64::MIN,
            -1.0,
            -f64::MIN_POSITIVE,
            -0.0,
            0.0,
            f64::MIN_POSITIVE,
            f64::EPSILON,
            1.0,
            f64::MAX,
            f64::INFINITY,
        ]
    }

    mod db_f64 {
        use super::*;

        #[test]
        #[allow(clippy::clone_on_copy)]
        fn db_f64_clone_should_equal_original() {
            let float = DbF64::from(1.5_f64);

            assert_eq!(float.clone(), float);
        }

        #[test]
        fn db_f64_copy_should_keep_original_usable() {
            let float = DbF64::from(1.5_f64);
            let copy = float;

            assert_eq!(float.to_f64(), copy.to_f64());
        }

        #[test]
        fn db_f64_debug_should_show_wrapped_value() {
            assert_eq!(format!("{:?}", DbF64::from(1.5_f64)), "DbF64(1.5)");
            assert_eq!(format!("{:?}", DbF64::from(f64::NAN)), "DbF64(NaN)");
            assert_eq!(format!("{:?}", DbF64::from(-0.0_f64)), "DbF64(-0.0)");
            assert_eq!(format!("{:?}", DbF64::from(f64::INFINITY)), "DbF64(inf)");
        }

        #[test]
        fn db_f64_should_be_one_word() {
            assert_eq!(std::mem::size_of::<DbF64>(), std::mem::size_of::<f64>());
        }

        mod to_f64 {
            use super::*;

            #[test]
            fn to_f64_should_return_wrapped_value_bit_for_bit() {
                for value in special_values() {
                    assert_eq!(DbF64::from(value).to_f64().to_bits(), value.to_bits());
                }
            }

            #[test]
            fn to_f64_nan_should_keep_payload() {
                let nan = f64::from_bits(0x7ff8_dead_beef_0001);

                assert_eq!(DbF64::from(nan).to_f64().to_bits(), nan.to_bits());
            }
        }

        mod hash {
            use super::*;

            #[allow(clippy::module_inception)]
            mod hash {
                use super::*;

                #[test]
                fn hash_should_be_equal_for_equal_values() {
                    for value in special_values() {
                        assert_eq!(hash_of(DbF64::from(value)), hash_of(DbF64::from(value)));
                    }
                }

                #[test]
                fn hash_should_distinguish_negative_zero() {
                    assert_ne!(hash_of(DbF64::from(0.0)), hash_of(DbF64::from(-0.0)));
                }

                #[test]
                fn hash_should_deduplicate_in_set() {
                    let set: HashSet<DbF64> = [1.0, 1.0, f64::NAN, f64::NAN, 0.0, -0.0]
                        .into_iter()
                        .map(DbF64::from)
                        .collect();

                    assert_eq!(set.len(), 4);
                }
            }
        }
        mod partial_eq {
            use super::*;

            mod eq {
                use super::*;

                #[test]
                fn eq_should_be_reflexive_even_for_nan() {
                    for value in special_values().into_iter().chain([f64::NAN, -f64::NAN]) {
                        let float = DbF64::from(value);

                        assert_eq!(float, float);
                    }
                }

                #[test]
                fn eq_nan_should_equal_same_nan_only() {
                    assert_eq!(DbF64::from(f64::NAN), DbF64::from(f64::NAN));
                    assert_ne!(DbF64::from(f64::NAN), DbF64::from(-f64::NAN));
                    assert_ne!(DbF64::from(f64::NAN), DbF64::from(f64::INFINITY));
                    assert_ne!(
                        DbF64::from(f64::from_bits(0x7ff8_0000_0000_0001)),
                        DbF64::from(f64::NAN)
                    );
                }

                #[test]
                fn eq_zero_should_differ_from_negative_zero() {
                    assert_ne!(DbF64::from(0.0), DbF64::from(-0.0));
                    assert_eq!(DbF64::from(-0.0), DbF64::from(-0.0));
                }

                #[test]
                fn eq_should_compare_values() {
                    assert_eq!(DbF64::from(1.0_f64), DbF64::from(1.0_f64));
                    assert_ne!(DbF64::from(1.0_f64), DbF64::from(1.0_f64 + f64::EPSILON));
                }
            }
        }
        mod ord {
            use super::*;

            mod cmp {
                use super::*;

                #[test]
                fn cmp_should_follow_total_order() {
                    let values = special_values();

                    for (i, left) in values.iter().enumerate() {
                        for (j, right) in values.iter().enumerate() {
                            assert_eq!(
                                DbF64::from(*left).cmp(&DbF64::from(*right)),
                                i.cmp(&j),
                                "{left} vs {right}"
                            );
                        }
                    }
                }

                #[test]
                fn cmp_nan_should_sort_outside_of_numbers() {
                    let nan = DbF64::from(f64::NAN);
                    let negative_nan = DbF64::from(-f64::NAN);

                    assert_eq!(nan.cmp(&DbF64::from(f64::INFINITY)), Ordering::Greater);
                    assert_eq!(
                        negative_nan.cmp(&DbF64::from(f64::NEG_INFINITY)),
                        Ordering::Less
                    );
                    assert_eq!(nan.cmp(&nan), Ordering::Equal);
                }

                #[test]
                fn cmp_negative_zero_should_be_less_than_zero() {
                    assert_eq!(DbF64::from(-0.0).cmp(&DbF64::from(0.0)), Ordering::Less);
                    assert_eq!(DbF64::from(0.0).cmp(&DbF64::from(-0.0)), Ordering::Greater);
                }

                #[test]
                fn cmp_should_be_equal_for_same_value() {
                    assert_eq!(DbF64::from(1.0).cmp(&DbF64::from(1.0)), Ordering::Equal);
                }
            }
        }
        mod partial_ord {
            use super::*;

            mod partial_cmp {
                use super::*;

                #[test]
                fn partial_cmp_should_sort_values() {
                    let mut vec = vec![
                        DbF64::from(1.3_f64),
                        DbF64::from(f64::NAN),
                        DbF64::from(-3.333_f64),
                        DbF64::from(f64::NEG_INFINITY),
                        DbF64::from(1.1_f64),
                    ];

                    vec.sort();

                    assert_eq!(
                        vec,
                        vec![
                            DbF64::from(f64::NEG_INFINITY),
                            DbF64::from(-3.333_f64),
                            DbF64::from(1.1_f64),
                            DbF64::from(1.3_f64),
                            DbF64::from(f64::NAN),
                        ]
                    );
                }

                #[test]
                fn partial_cmp_should_always_return_some() {
                    for left in special_values() {
                        assert!(
                            DbF64::from(left)
                                .partial_cmp(&DbF64::from(f64::NAN))
                                .is_some()
                        );
                    }
                }

                #[test]
                fn partial_cmp_should_agree_with_cmp() {
                    assert_eq!(
                        DbF64::from(1.0).partial_cmp(&DbF64::from(2.0)),
                        Some(Ordering::Less)
                    );
                    assert!(DbF64::from(1.0) < DbF64::from(2.0));
                    assert!(DbF64::from(f64::NAN) >= DbF64::from(f64::NAN));
                }
            }
        }
        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_f32_should_widen_exactly() {
                    assert_eq!(DbF64::from(1.5_f32).to_f64(), 1.5_f64);
                    assert_eq!(DbF64::from(f32::MAX).to_f64(), f32::MAX as f64);
                    assert_eq!(DbF64::from(f32::INFINITY).to_f64(), f64::INFINITY);
                    assert!(DbF64::from(f32::NAN).to_f64().is_nan());
                    assert!(DbF64::from(-0.0_f32).to_f64().is_sign_negative());
                }

                #[test]
                fn from_f32_should_expose_binary_representation_of_decimals() {
                    assert_ne!(DbF64::from(0.1_f32).to_f64(), 0.1_f64);
                    assert_eq!(DbF64::from(0.1_f32).to_f64(), f64::from(0.1_f32));
                }

                #[test]
                fn from_f64_should_keep_value() {
                    for value in special_values() {
                        assert_eq!(DbF64::from(value).to_f64().to_bits(), value.to_bits());
                    }
                }
            }
        }

        #[allow(clippy::module_inception)]
        mod serialize {
            use super::*;

            #[allow(clippy::module_inception)]
            mod serialize {
                use super::*;

                #[test]
                fn serialize_should_round_trip() {
                    let float = DbF64::from(0.1_f64 + 0.2_f64);
                    let bytes = float.serialize();

                    assert_eq!(bytes.len() as u64, float.serialized_size());
                    assert_eq!(DbF64::deserialize(&bytes).unwrap(), float);
                }

                #[test]
                fn serialize_should_round_trip_special_values_bit_for_bit() {
                    for value in special_values().into_iter().chain([
                        f64::NAN,
                        -f64::NAN,
                        f64::from_bits(0x7ff0_0000_0000_0001),
                    ]) {
                        let float = DbF64::from(value);

                        let restored = DbF64::deserialize(&float.serialize()).unwrap();

                        assert_eq!(restored.to_f64().to_bits(), value.to_bits());
                    }
                }

                #[test]
                fn serialize_should_use_eight_little_endian_bytes() {
                    assert_eq!(DbF64::from(1.0).serialize(), 1.0_f64.to_le_bytes().to_vec());
                    assert_eq!(DbF64::from(0.0).serialized_size(), 8);
                }
            }

            mod deserialize {
                use super::*;

                #[test]
                fn deserialize_empty_and_short_input_should_fail() {
                    for len in 0..8 {
                        assert!(DbF64::deserialize(&vec![0_u8; len]).is_err(), "len {len}");
                    }
                }

                #[test]
                fn deserialize_should_ignore_trailing_bytes() {
                    let mut bytes = DbF64::from(2.5).serialize();
                    bytes.extend([0xFF; 4]);

                    assert_eq!(DbF64::deserialize(&bytes).unwrap(), DbF64::from(2.5));
                }
            }
        }

        mod stable_hash {
            use super::*;

            #[allow(clippy::module_inception)]
            mod stable_hash {
                use super::*;

                #[test]
                fn stable_hash_should_equal_hash_of_bits() {
                    assert_eq!(
                        DbF64::from(1.0_f64).stable_hash(),
                        1.0_f64.to_bits().stable_hash()
                    );
                    assert_ne!(DbF64::from(1.0_f64).stable_hash(), 0);
                }

                #[test]
                fn stable_hash_should_distinguish_zero_signs() {
                    assert_eq!(DbF64::from(0.0).stable_hash(), 0);
                    assert_ne!(DbF64::from(-0.0).stable_hash(), 0);
                }

                #[test]
                fn stable_hash_should_be_pinned() {
                    assert_eq!(DbF64::from(1.0).stable_hash(), 0x3ff0_0000_0000_0000);
                }
            }
        }
    }
}
