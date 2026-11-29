/// Bitwise operation for [`Amend::AddBitwise`] and [`Amend::RemoveBitwise`].
/// For integers (`i64`, `u64`) and bytes the bitwise op is applied directly.
/// Other types fall back to `Add` or `Remove` semantics respectively.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub enum BitwiseOp {
    /// Bitwise AND (`existing & value`).
    And,
    /// Bitwise OR (`existing | value`).
    Or,
    /// Bitwise XOR (`existing ^ value`).
    Xor,
}

/// Amend operation for insert/remove value queries.
/// Controls how values are applied to existing properties.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub enum Amend {
    /// Default behavior: overwrite the existing value.
    #[default]
    None,

    /// Add to / increment / append / concatenate the existing value.
    /// For numerics: adds the new value to the existing one.
    /// For strings: concatenates the new string to the existing one.
    /// For bytes: appends the new bytes to the existing byte array.
    /// For vec types: extends the existing list with the new elements.
    /// A scalar value can also be pushed onto the matching vec type.
    /// If the key does not exist, falls back to a regular insert.
    Add,

    /// Remove from / decrement the existing value.
    /// For numerics: subtracts the new value from the existing one.
    /// For strings: removes all occurrences of the substring.
    /// For bytes: error is returned as removing from a byte array is not semantically clear operation.
    /// For vec types: removes first occurrence of each element.
    /// A scalar value can also be removed from the matching vec type.
    /// If the key does not exist, this is a no-op.
    Remove,

    /// Apply a bitwise operation in an "add" context.
    /// For integer types (`i64`, `u64`) the bitwise op is applied directly,
    /// with cross-type `i64`↔`u64` interop.
    /// For bytes the op is applied element-wise (shorter operand zero-padded).
    /// For all other types falls back to `Add` semantics
    /// (concatenate, extend, etc.).
    /// If the key does not exist, falls back to a regular insert.
    AddBitwise(BitwiseOp),

    /// Apply a bitwise operation in a "remove" context.
    /// For integer types (`i64`, `u64`) the bitwise op is applied directly,
    /// with cross-type `i64`↔`u64` interop.
    /// For bytes the op is applied element-wise (shorter operand zero-padded).
    /// For all other types falls back to `Remove` semantics
    /// (subtract, remove occurrences, etc.).
    /// If the key does not exist, this is a no-op (same as `Remove`).
    RemoveBitwise(BitwiseOp),
}

impl Amend {
    /// Returns true if this is `Amend::None` (the default).
    /// Used by serde `skip_serializing_if` to omit the field
    /// when it's the default value.
    pub fn is_none(&self) -> bool {
        matches!(self, Amend::None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::test_helpers::*;

    mod bitwise_op {
        use super::*;

        #[test]
        fn bitwise_op_should_clone_copy_compare_and_debug_print() {
            let op = BitwiseOp::And;
            let copy = op;

            assert_eq!(op, copy);
            assert_ne!(BitwiseOp::And, BitwiseOp::Or);
            assert_ne!(BitwiseOp::Or, BitwiseOp::Xor);
            assert_eq!(format!("{:?}", BitwiseOp::Xor), "Xor");
        }

        #[cfg(feature = "derive")]
        #[test]
        fn bitwise_op_should_round_trip_through_agdb_serialize() {
            for op in [BitwiseOp::And, BitwiseOp::Or, BitwiseOp::Xor] {
                agdb_round_trip(&op);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn bitwise_op_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&BitwiseOp::And), r#""And""#);
            assert_eq!(serde_round_trip(&BitwiseOp::Or), r#""Or""#);
            assert_eq!(serde_round_trip(&BitwiseOp::Xor), r#""Xor""#);
        }
    }

    mod amend {
        use super::*;

        fn every() -> Vec<Amend> {
            vec![
                Amend::None,
                Amend::Add,
                Amend::Remove,
                Amend::AddBitwise(BitwiseOp::And),
                Amend::AddBitwise(BitwiseOp::Or),
                Amend::RemoveBitwise(BitwiseOp::Xor),
            ]
        }

        #[test]
        fn amend_should_clone_compare_and_debug_print() {
            derives(Amend::Add, Amend::Remove);
            derives(
                Amend::AddBitwise(BitwiseOp::And),
                Amend::AddBitwise(BitwiseOp::Or),
            );
            derives(
                Amend::AddBitwise(BitwiseOp::And),
                Amend::RemoveBitwise(BitwiseOp::And),
            );
        }

        #[cfg(feature = "derive")]
        #[test]
        fn amend_should_round_trip_through_agdb_serialize() {
            for amend in every() {
                agdb_round_trip(&amend);
            }
        }

        #[cfg(feature = "derive")]
        #[test]
        fn amend_should_deserialize_what_it_serialized() {
            use crate::AgdbSerialize;

            for amend in every() {
                assert_eq!(Amend::deserialize(&amend.serialize()).unwrap(), amend);
            }
        }

        #[cfg(feature = "derive")]
        #[test]
        fn amend_deserialize_invalid_variant_should_fail() {
            use crate::AgdbSerialize;

            let error = Amend::deserialize(&[u8::MAX]).unwrap_err();

            assert_eq!(error.description, "Invalid enum variant");
            assert_eq!(error.ty, crate::DbErrorType::TypeError);
        }

        #[cfg(feature = "serde")]
        #[test]
        fn amend_should_round_trip_through_serde() {
            for amend in every() {
                serde_round_trip(&amend);
            }

            assert_eq!(serde_round_trip(&Amend::Add), r#""Add""#);
            assert_eq!(
                serde_round_trip(&Amend::RemoveBitwise(BitwiseOp::Xor)),
                r#"{"RemoveBitwise":"Xor"}"#
            );
        }

        #[test]
        fn amend_default_should_be_none() {
            assert_eq!(Amend::default(), Amend::None);
        }

        mod is_none {
            use super::*;

            #[test]
            fn is_none_should_be_true_only_for_none() {
                for amend in every() {
                    assert_eq!(amend.is_none(), amend == Amend::None, "amend: {amend:?}");
                }
            }
        }
    }
}
