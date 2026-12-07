use crate::DbError;
use crate::DbErrorType;
use crate::utilities::serialize::Serialize;
use crate::utilities::serialize::SerializeStatic;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DbValueIndex {
    value: [u8; 16],
}

impl DbValueIndex {
    pub fn new() -> Self {
        Self { value: [0_u8; 16] }
    }

    pub fn from_data(value: [u8; 16]) -> Self {
        Self { value }
    }

    pub fn data(&self) -> [u8; 16] {
        self.value
    }

    pub fn get_type(&self) -> u8 {
        self.value[15] >> 4
    }

    pub fn index(&self) -> u64 {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&self.value[0..std::mem::size_of::<u64>()]);
        u64::from_le_bytes(bytes)
    }

    pub fn is_value(&self) -> bool {
        self.size() != 0 || self.index() == 0
    }

    pub fn set_type(&mut self, value: u8) {
        debug_assert!(value < 16, "DbValueIndex type must fit in 4 bits");
        let v = (value << 4) | self.size();
        self.value[15] = v;
    }

    pub fn set_index(&mut self, index: u64) {
        self.set_size(0);
        self.value[0..std::mem::size_of::<u64>()].copy_from_slice(&index.to_le_bytes());
        self.value[std::mem::size_of::<u64>()..15].fill(0);
    }

    pub fn set_value(&mut self, value: &[u8]) -> bool {
        if value.len() > 15 {
            return false;
        }

        self.set_size(value.len() as u8);
        self.value[0..(value.len())].copy_from_slice(value);
        self.value[value.len()..15].fill(0);

        true
    }

    pub fn size(&self) -> u8 {
        self.value[15] & 0b00001111
    }

    pub fn value(&self) -> &[u8] {
        let pos = self.size();
        &self.value[0..(pos as usize)]
    }

    fn set_size(&mut self, size: u8) {
        let v = (size & 0b00001111) | (self.value[15] & 0b11110000);
        self.value[15] = v;
    }
}

impl Serialize for DbValueIndex {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.value);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        if bytes.len() < 16 {
            return Err(DbError::db(
                DbErrorType::NotEnoughData,
                format!(
                    "DbValueIndex deserialization error: got {} bytes, expected at least 16 bytes",
                    bytes.len()
                ),
            ));
        }

        let mut index = Self::default();
        index.value.copy_from_slice(&bytes[0..16]);
        Ok((index, 16))
    }

    fn serialized_size(&self) -> u64 {
        Self::serialized_size_static()
    }
}

impl SerializeStatic for DbValueIndex {
    fn serialized_size_static() -> u64 {
        16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod db_value_index {
        use super::*;

        #[test]
        fn db_value_index_debug_should_show_bytes() {
            assert_eq!(
                format!("{:?}", DbValueIndex::new()),
                "DbValueIndex { value: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] }"
            );
        }

        #[test]
        #[allow(clippy::clone_on_copy)]
        fn db_value_index_clone_should_equal_original() {
            let mut index = DbValueIndex::new();
            index.set_type(4);
            index.set_value(&[9, 8, 7]);

            assert_eq!(index, index.clone());
        }

        #[test]
        fn db_value_index_eq_should_compare_all_bytes() {
            let mut left = DbValueIndex::new();
            let mut right = DbValueIndex::new();

            assert_eq!(left, right);

            left.set_type(1);
            assert_ne!(left, right);

            right.set_type(1);
            assert_eq!(left, right);

            left.set_index(1);
            assert_ne!(left, right);
        }

        #[test]
        fn db_value_index_default_should_equal_new() {
            assert_eq!(DbValueIndex::default(), DbValueIndex::new());
        }

        #[test]
        fn db_value_index_set_value_should_keep_type_and_replace_index() {
            let mut index = DbValueIndex::new();
            index.set_type(7);
            index.set_index(u64::MAX);

            assert!(index.set_value(&[1, 2]));

            assert_eq!(index.get_type(), 7);
            assert_eq!(index.value(), [1, 2]);
        }

        #[test]
        fn db_value_index_set_index_should_keep_type_and_drop_value() {
            let mut index = DbValueIndex::new();
            index.set_type(7);
            assert!(index.set_value(&[1, 2, 3]));

            index.set_index(42);

            assert_eq!(index.get_type(), 7);
            assert_eq!(index.size(), 0);
            assert_eq!(index.index(), 42);
            assert!(index.value().is_empty());
        }

        #[test]
        fn db_value_index_set_type_should_keep_size_and_value() {
            let mut index = DbValueIndex::new();
            assert!(index.set_value(&[1, 2, 3, 4]));

            index.set_type(9);

            assert_eq!(index.get_type(), 9);
            assert_eq!(index.size(), 4);
            assert_eq!(index.value(), [1, 2, 3, 4]);
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_be_zeroed_empty_value() {
                let index = DbValueIndex::new();

                assert_eq!(index.data(), [0_u8; 16]);
                assert_eq!(index.get_type(), 0);
                assert_eq!(index.size(), 0);
                assert_eq!(index.index(), 0);
                assert!(index.is_value());
                assert!(index.value().is_empty());
            }
        }

        mod from_data {
            use super::*;

            #[test]
            fn from_data_should_keep_bytes() {
                let data = [1_u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0x5A];

                let index = DbValueIndex::from_data(data);

                assert_eq!(index.data(), data);
                assert_eq!(index.get_type(), 5);
                assert_eq!(index.size(), 0xA);
                assert_eq!(index.value(), &data[0..10]);
            }

            #[test]
            fn from_data_should_round_trip_through_data() {
                for byte in [0_u8, 1, 0x0F, 0xF0, 0xFF] {
                    let data = [byte; 16];

                    assert_eq!(DbValueIndex::from_data(data).data(), data);
                }
            }
        }

        mod get_type {
            use super::*;

            #[test]
            fn get_type_should_return_high_nibble_of_last_byte() {
                for ty in 0..16_u8 {
                    let mut data = [0_u8; 16];
                    data[15] = (ty << 4) | 0x0F;

                    assert_eq!(DbValueIndex::from_data(data).get_type(), ty);
                }
            }
        }

        mod set_type {
            use super::*;

            #[test]
            fn set_type_should_store_every_valid_type() {
                for ty in 0..16_u8 {
                    let mut index = DbValueIndex::new();

                    index.set_type(ty);

                    assert_eq!(index.get_type(), ty);
                    assert_eq!(index.size(), 0);
                }
            }

            #[test]
            #[cfg(debug_assertions)]
            #[should_panic(expected = "DbValueIndex type must fit in 4 bits")]
            fn set_type_above_nibble_should_panic_in_debug() {
                DbValueIndex::new().set_type(0x10);
            }

            #[test]
            fn set_type_largest_should_be_stored() {
                let mut index = DbValueIndex::new();

                index.set_type(0x0F);

                assert_eq!(index.get_type(), 0x0F);
                assert_eq!(index.size(), 0);
            }

            #[test]
            fn set_type_should_replace_previous_type() {
                let mut index = DbValueIndex::new();
                index.set_type(0x0F);

                index.set_type(1);

                assert_eq!(index.get_type(), 1);
            }

            #[test]
            fn set_type_should_not_touch_index_bytes() {
                let mut index = DbValueIndex::new();
                index.set_index(u64::MAX);

                index.set_type(3);

                assert_eq!(index.index(), u64::MAX);
            }
        }

        mod value {
            use super::*;

            #[test]
            fn value_should_return_set_bytes() {
                let mut index = DbValueIndex::default();
                let value = vec![1_u8, 2_u8, 3_u8];

                assert!(index.set_value(&value));

                assert_eq!(index.value(), value);
                assert_eq!(index.size(), 3);
                assert!(index.is_value());
            }

            #[test]
            fn value_with_type_should_keep_type_and_size() {
                let mut index = DbValueIndex::default();
                let value = vec![1_u8, 2_u8, 3_u8];
                index.set_type(5);

                assert!(index.set_value(&value));

                assert_eq!(index.value(), value);
                assert_eq!(index.size(), 3);
                assert_eq!(index.get_type(), 5);
                assert!(index.is_value());
            }

            #[test]
            fn value_of_max_size_should_fit() {
                let mut index = DbValueIndex::default();
                let value = vec![1_u8; 15];

                assert!(index.set_value(&value));

                assert_eq!(index.value(), value);
                assert_eq!(index.size(), 15);
                assert!(index.is_value());
            }

            #[test]
            fn value_of_every_size_should_round_trip() {
                for len in 0..=15_u8 {
                    let mut index = DbValueIndex::default();
                    index.set_type(0x0A);
                    let value: Vec<u8> = (1..=len).collect();

                    assert!(index.set_value(&value));

                    assert_eq!(index.value(), value);
                    assert_eq!(index.size(), len);
                    assert_eq!(index.get_type(), 0x0A);
                    assert!(index.is_value());
                }
            }

            #[test]
            fn value_shortened_should_hide_stale_bytes() {
                let mut index = DbValueIndex::default();
                assert!(index.set_value(&[1; 15]));

                assert!(index.set_value(&[2, 3]));

                assert_eq!(index.value(), [2, 3]);
                assert_eq!(index.size(), 2);
            }

            #[test]
            fn value_too_large_should_be_rejected_without_change() {
                let mut index = DbValueIndex::default();
                index.set_type(2);

                assert!(!index.set_value(&[1_u8; 16]));

                assert_eq!(index.value(), Vec::<u8>::new());
                assert_eq!(index.size(), 0);
                assert_eq!(index.get_type(), 2);
                assert!(index.is_value());
            }

            #[test]
            fn value_too_large_should_keep_previous_value() {
                let mut index = DbValueIndex::default();
                assert!(index.set_value(&[1, 2, 3]));

                assert!(!index.set_value(&[9_u8; 1 << 16]));

                assert_eq!(index.value(), [1, 2, 3]);
            }
        }

        mod set_value {
            use super::*;

            #[test]
            fn set_value_shorter_should_zero_leftover_bytes() {
                let mut index = DbValueIndex::new();
                index.set_type(3);
                assert!(index.set_value(&[1; 15]));

                assert!(index.set_value(&[2, 3]));

                let mut expected = DbValueIndex::new();
                expected.set_type(3);
                assert!(expected.set_value(&[2, 3]));
                assert_eq!(index, expected);
                assert_eq!(index.data()[2..15], [0_u8; 13]);
            }

            #[test]
            fn set_value_empty_should_zero_all_value_bytes() {
                let mut index = DbValueIndex::new();
                assert!(index.set_value(&[7; 15]));

                assert!(index.set_value(&[]));

                assert_eq!(index.data()[0..15], [0_u8; 15]);
            }

            #[test]
            fn set_value_too_long_should_keep_the_index_unchanged() {
                let mut index = DbValueIndex::new();
                assert!(index.set_value(&[7; 4]));
                let before = index;

                assert!(!index.set_value(&[1; 16]));

                assert_eq!(index, before);
            }

            #[test]
            fn set_value_empty_should_make_empty_inline_value() {
                let mut index = DbValueIndex::default();
                index.set_index(5);

                assert!(index.set_value(&[]));

                assert_eq!(index.size(), 0);
                assert!(index.value().is_empty());
            }
        }

        mod is_value {
            use super::*;

            #[test]
            fn is_value_should_be_true_for_empty_index() {
                assert!(DbValueIndex::new().is_value());
            }

            #[test]
            fn is_value_should_be_false_for_nonzero_index() {
                let mut index = DbValueIndex::new();

                index.set_index(1);

                assert!(!index.is_value());
            }

            #[test]
            fn is_value_should_be_true_for_zero_index() {
                let mut index = DbValueIndex::new();
                index.set_index(5);

                index.set_index(0);

                assert!(index.is_value());
            }

            #[test]
            fn is_value_should_be_true_for_value_even_with_nonzero_bytes() {
                let mut index = DbValueIndex::new();

                assert!(index.set_value(&[1]));

                assert!(index.is_value());
                assert_ne!(index.index(), 0);
            }
        }

        mod index {
            use super::*;

            #[test]
            fn index_should_return_first_eight_bytes_little_endian() {
                let mut data = [0_u8; 16];
                data[0] = 1;
                data[1] = 2;
                data[8] = 0xFF;

                assert_eq!(DbValueIndex::from_data(data).index(), 0x0201);
            }
        }

        mod set_index {
            use super::*;

            #[test]
            fn set_index_should_zero_bytes_of_a_previous_value() {
                let mut index = DbValueIndex::new();
                assert!(index.set_value(&[9; 15]));

                index.set_index(1);

                let mut expected = DbValueIndex::new();
                expected.set_index(1);
                assert_eq!(index, expected);
                assert_eq!(index.data()[8..15], [0_u8; 7]);
            }

            #[test]
            fn set_index_should_clear_value_and_store_index() {
                let mut index = DbValueIndex::default();

                index.set_index(10_u64);

                assert_eq!(index.value(), Vec::<u8>::new());
                assert_eq!(index.size(), 0);
                assert_eq!(index.index(), 10_u64);
                assert!(!index.is_value());
            }

            #[test]
            fn set_index_should_store_boundaries() {
                for value in [0_u64, 1, u32::MAX as u64, 1 << 56, u64::MAX] {
                    let mut index = DbValueIndex::default();

                    index.set_index(value);

                    assert_eq!(index.index(), value);
                    assert_eq!(index.is_value(), value == 0);
                }
            }
        }

        mod size {
            use super::*;

            #[test]
            fn size_should_return_low_nibble_of_last_byte() {
                for size in 0..16_u8 {
                    let mut data = [0_u8; 16];
                    data[15] = 0xA0 | size;

                    assert_eq!(DbValueIndex::from_data(data).size(), size);
                }
            }
        }

        mod serialize {
            use super::*;

            #[allow(clippy::module_inception)]
            mod serialize {
                use super::*;

                #[test]
                fn serialize_should_round_trip() {
                    let mut index = DbValueIndex::new();
                    assert!(index.set_value(&[1_u8, 2_u8, 3_u8]));

                    let data = index.serialize();
                    let other_index = DbValueIndex::deserialize(&data).unwrap();

                    assert_eq!(index, other_index);
                }

                #[test]
                fn serialize_should_return_raw_sixteen_bytes() {
                    let data = [7_u8; 16];

                    assert_eq!(DbValueIndex::from_data(data).serialize(), data.to_vec());
                }

                #[test]
                fn serialize_should_round_trip_index_and_type() {
                    let mut index = DbValueIndex::new();
                    index.set_type(6);
                    index.set_index(123_456_789);

                    let restored = DbValueIndex::deserialize(&index.serialize()).unwrap();

                    assert_eq!(restored, index);
                    assert_eq!(restored.index(), 123_456_789);
                    assert_eq!(restored.get_type(), 6);
                }
            }

            mod deserialize {
                use super::*;

                #[test]
                fn deserialize_short_input_should_fail_with_not_enough_data() {
                    for len in 0..16 {
                        let error = DbValueIndex::deserialize(&vec![1_u8; len]).unwrap_err();

                        assert_eq!(error.ty, DbErrorType::NotEnoughData);
                        assert_eq!(
                            error.description,
                            format!(
                                "DbValueIndex deserialization error: got {len} bytes, expected at least 16 bytes"
                            )
                        );
                    }
                }

                #[test]
                fn deserialize_long_input_should_use_first_sixteen_bytes() {
                    let mut bytes = vec![3_u8; 16];
                    bytes.extend([9_u8; 100]);

                    let index = DbValueIndex::deserialize(&bytes).unwrap();

                    assert_eq!(index.data(), [3_u8; 16]);
                }

                #[test]
                fn deserialize_should_accept_any_bytes() {
                    for byte in [0_u8, 0xFF, 0xA5] {
                        assert_eq!(
                            DbValueIndex::deserialize(&[byte; 16]).unwrap().data(),
                            [byte; 16]
                        );
                    }
                }
            }

            mod serialized_size {
                use super::*;

                #[test]
                fn serialized_size_should_be_sixteen() {
                    assert_eq!(DbValueIndex::default().serialized_size(), 16);
                    assert_eq!(DbValueIndex::default().serialize().len(), 16);
                }
            }
        }

        mod serialize_static {
            use super::*;

            mod serialized_size_static {
                use super::*;

                #[test]
                fn serialized_size_static_should_be_sixteen() {
                    assert_eq!(DbValueIndex::serialized_size_static(), 16);
                }
            }
        }
    }
}
