use crate::AgdbSerialize;
use crate::BitwiseOp;
use crate::DbError;
use crate::DbErrorType;
use crate::DbTypeMarker;
use crate::QueryId;
use crate::db::db_f64::DbF64;
use crate::utilities::stable_hash::StableHash;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fmt::Result as DisplayResult;
use std::net::IpAddr;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::SystemTime;

const F64_EXACT_INT_MAX: u64 = 1 << 53;

/// Database value is a strongly typed value.
///
/// It is an enum of limited number supported types
/// that are universal across all platforms
/// and programming languages.
///
/// The value is constructible from large number of
/// raw types or associated types (e.g. i32, &str, etc.).
/// Getting the raw value back as string can be done
/// with `to_string()` but otherwise requires a `match`.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "derive", derive(agdb::DbSerialize))]
pub enum DbValue {
    /// Byte array, sometimes referred to as blob
    Bytes(Vec<u8>),

    /// 64-bit wide signed integer
    I64(i64),

    /// 64-bit wide unsigned integer
    U64(u64),

    /// 64-bit floating point number
    F64(DbF64),

    /// UTF-8 string
    String(String),

    /// List of 64-bit wide signed integers
    VecI64(Vec<i64>),

    /// List of 64-bit wide unsigned integers
    VecU64(Vec<u64>),

    /// List of 64-bit floating point numbers
    VecF64(Vec<DbF64>),

    /// List of UTF-8 strings
    VecString(Vec<String>),

    /// List of database values (heterogeneous)
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    VecDbValue(Vec<DbValue>),

    /// No value, the value of a key that is a label
    None,
}

/// Newtype wrapper around `Vec<DbValue>` used for blanket `From` conversions.
pub struct DbValues(pub Vec<DbValue>);

pub(crate) const NONE_META_VALUE: u8 = 0_u8;
pub(crate) const BYTES_META_VALUE: u8 = 1_u8;
pub(crate) const I64_META_VALUE: u8 = 2_u8;
pub(crate) const U64_META_VALUE: u8 = 3_u8;
pub(crate) const F64_META_VALUE: u8 = 4_u8;
pub(crate) const STRING_META_VALUE: u8 = 5_u8;
pub(crate) const VEC_I64_META_VALUE: u8 = 6_u8;
pub(crate) const VEC_U64_META_VALUE: u8 = 7_u8;
pub(crate) const VEC_F64_META_VALUE: u8 = 8_u8;
pub(crate) const VEC_STRING_META_VALUE: u8 = 9_u8;
pub(crate) const VEC_DBVALUE_META_VALUE: u8 = 10_u8;

impl DbValue {
    /// Returns `&Vec<u8>` or an error if the value is
    /// of a different type.
    pub fn bytes(&self) -> Result<&Vec<u8>, DbError> {
        match self {
            DbValue::Bytes(v) => Ok(v),
            DbValue::I64(_) => Self::type_error("i64", "bytes"),
            DbValue::U64(_) => Self::type_error("u64", "bytes"),
            DbValue::F64(_) => Self::type_error("f64", "bytes"),
            DbValue::String(_) => Self::type_error("string", "bytes"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "bytes"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "bytes"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "bytes"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "bytes"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "bytes"),
            DbValue::None => Self::type_error("none", "bytes"),
        }
    }

    /// Returns `&String` or an error if the value is
    /// of a different type.
    pub fn string(&self) -> Result<&String, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "string"),
            DbValue::I64(_) => Self::type_error("i64", "string"),
            DbValue::U64(_) => Self::type_error("u64", "string"),
            DbValue::F64(_) => Self::type_error("f64", "string"),
            DbValue::String(v) => Ok(v),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "string"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "string"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "string"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "string"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "string"),
            DbValue::None => Self::type_error("none", "string"),
        }
    }

    /// Returns `bool` possibly converted from `i64`, `u64`, `f64` or `string`.
    /// For numerical types any non-zero value will be `true`. For `string` only
    /// "1" or "true" will be `true` and all other string values will be `false`.
    /// Conversion from bytes or vectorized types is an error.
    pub fn to_bool(&self) -> Result<bool, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "bool"),
            DbValue::I64(v) => Ok(*v != 0),
            DbValue::U64(v) => Ok(*v != 0),
            DbValue::F64(v) => Ok(v.to_f64() != 0.0),
            DbValue::String(v) => Ok(v == "true" || v == "1"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "bool"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "bool"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "bool"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "bool"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "bool"),
            DbValue::None => Self::type_error("none", "bool"),
        }
    }

    /// Returns `DbF64` possibly converted from `i64` or `u64`
    /// or an error if the conversion failed or the value is of
    /// a different type. Integers convert only if they are exactly
    /// representable as `f64`, i.e. `i64` in `-(2^53)..=2^53` and
    /// `u64` in `0..=2^53`.
    pub fn to_f64(&self) -> Result<DbF64, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "f64"),
            DbValue::I64(v) if v.unsigned_abs() <= F64_EXACT_INT_MAX => Ok(DbF64::from(*v as f64)),
            DbValue::I64(v) => Self::lossy_f64_error(v),
            DbValue::U64(v) if *v <= F64_EXACT_INT_MAX => Ok(DbF64::from(*v as f64)),
            DbValue::U64(v) => Self::lossy_f64_error(v),
            DbValue::F64(v) => Ok(*v),
            DbValue::String(_) => Self::type_error("string", "f64"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "f64"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "f64"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "f64"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "f64"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "f64"),
            DbValue::None => Self::type_error("none", "f64"),
        }
    }

    /// Returns `i64` possibly converted from `u64`
    /// or an error if the conversion failed or the value is of
    /// a different type.
    pub fn to_i64(&self) -> Result<i64, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "i64"),
            DbValue::I64(v) => Ok(*v),
            DbValue::U64(v) => Ok(i64::try_from(*v)?),
            DbValue::F64(_) => Self::type_error("f64", "i64"),
            DbValue::String(_) => Self::type_error("string", "i64"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "i64"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "i64"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "i64"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "i64"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "i64"),
            DbValue::None => Self::type_error("none", "i64"),
        }
    }

    /// Returns `u64` possibly converted from `i64`
    /// or an error if the conversion failed or the value is of
    /// a different type.
    pub fn to_u64(&self) -> Result<u64, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "u64"),
            DbValue::I64(v) => Ok(u64::try_from(*v)?),
            DbValue::U64(v) => Ok(*v),
            DbValue::F64(_) => Self::type_error("f64", "u64"),
            DbValue::String(_) => Self::type_error("string", "u64"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "u64"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "u64"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "u64"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "u64"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "u64"),
            DbValue::None => Self::type_error("none", "u64"),
        }
    }

    /// Returns `&Vec<DbF64>` or an error if the value is
    /// of a different type.
    pub fn vec_f64(&self) -> Result<&Vec<DbF64>, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "vec<f64>"),
            DbValue::I64(_) => Self::type_error("i64", "vec<f64>"),
            DbValue::U64(_) => Self::type_error("u64", "vec<f64>"),
            DbValue::F64(_) => Self::type_error("f64", "vec<f64>"),
            DbValue::String(_) => Self::type_error("string", "vec<f64>"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "vec<f64>"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "vec<f64>"),
            DbValue::VecF64(v) => Ok(v),
            DbValue::VecString(_) => Self::type_error("vec<string>", "vec<f64>"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "vec<f64>"),
            DbValue::None => Self::type_error("none", "vec<f64>"),
        }
    }

    /// Returns `&Vec<i64>` or an error if the value is
    /// of a different type.
    pub fn vec_i64(&self) -> Result<&Vec<i64>, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "vec<i64>"),
            DbValue::I64(_) => Self::type_error("i64", "vec<i64>"),
            DbValue::U64(_) => Self::type_error("u64", "vec<i64>"),
            DbValue::F64(_) => Self::type_error("f64", "vec<i64>"),
            DbValue::String(_) => Self::type_error("string", "vec<i64>"),
            DbValue::VecI64(v) => Ok(v),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "vec<i64>"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "vec<i64>"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "vec<i64>"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "vec<i64>"),
            DbValue::None => Self::type_error("none", "vec<i64>"),
        }
    }

    /// Returns `&Vec<u64>` or an error if the value is
    /// of a different type.
    pub fn vec_u64(&self) -> Result<&Vec<u64>, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "vec<u64>"),
            DbValue::I64(_) => Self::type_error("i64", "vec<u64>"),
            DbValue::U64(_) => Self::type_error("u64", "vec<u64>"),
            DbValue::F64(_) => Self::type_error("f64", "vec<u64>"),
            DbValue::String(_) => Self::type_error("string", "vec<u64>"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "vec<u64>"),
            DbValue::VecU64(v) => Ok(v),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "vec<u64>"),
            DbValue::VecString(_) => Self::type_error("vec<string>", "vec<u64>"),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "vec<u64>"),
            DbValue::None => Self::type_error("none", "vec<u64>"),
        }
    }

    /// Returns `&Vec<String>` or an error if the value is
    /// of a different type.
    pub fn vec_string(&self) -> Result<&Vec<String>, DbError> {
        match self {
            DbValue::Bytes(_) => Self::type_error("bytes", "vec<string>"),
            DbValue::I64(_) => Self::type_error("i64", "vec<string>"),
            DbValue::U64(_) => Self::type_error("u64", "vec<string>"),
            DbValue::F64(_) => Self::type_error("f64", "vec<string>"),
            DbValue::String(_) => Self::type_error("string", "vec<string>"),
            DbValue::VecI64(_) => Self::type_error("vec<i64>", "vec<string>"),
            DbValue::VecU64(_) => Self::type_error("vec<u64>", "vec<string>"),
            DbValue::VecF64(_) => Self::type_error("vec<f64>", "vec<string>"),
            DbValue::VecString(v) => Ok(v),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "vec<string>"),
            DbValue::None => Self::type_error("none", "vec<string>"),
        }
    }

    /// Returns `&Vec<DbValue>` or an error if the value is
    /// of a different type.
    pub fn vec_db_value(&self) -> Result<&Vec<DbValue>, DbError> {
        match self {
            DbValue::VecDbValue(v) => Ok(v),
            _ => Self::type_error(self.type_name(), "vec<db_value>"),
        }
    }

    /// Returns `Vec<bool>` possibly converted from `bytes` or vectorized types.
    /// For numerical types any non-zero value will be `true`. For `string` only
    /// "1" or "true" will be `true` and all other string values will be `false`.
    /// Conversion from i64, u64, f64 and string is an error.
    pub fn vec_bool(&self) -> Result<Vec<bool>, DbError> {
        match self {
            DbValue::Bytes(v) => Ok(v.iter().map(|b| *b != 0).collect()),
            DbValue::I64(_) => Self::type_error("i64", "vec<bool>"),
            DbValue::U64(_) => Self::type_error("u64", "vec<bool>"),
            DbValue::F64(_) => Self::type_error("f64", "vec<bool>"),
            DbValue::String(_) => Self::type_error("string", "vec<bool>"),
            DbValue::VecI64(v) => Ok(v.iter().map(|i| *i != 0).collect()),
            DbValue::VecU64(v) => Ok(v.iter().map(|i| *i != 0).collect()),
            DbValue::VecF64(v) => Ok(v.iter().map(|i| i.to_f64() != 0.0).collect()),
            DbValue::VecString(v) => Ok(v.iter().map(|s| s == "true" || s == "1").collect()),
            DbValue::VecDbValue(_) => Self::type_error("vec<db_value>", "vec<bool>"),
            DbValue::None => Self::type_error("none", "vec<bool>"),
        }
    }

    /// Produces a new value by *adding* `other` to `self`.
    ///
    /// Numeric types saturate; strings and byte vectors are concatenated;
    /// vector types are extended (or a scalar is pushed).
    /// Returns an error when the types are incompatible.
    pub fn amend_add(&self, other: &DbValue) -> Result<DbValue, DbError> {
        match (self, other) {
            (DbValue::I64(a), DbValue::I64(b)) => Ok(DbValue::I64(a.saturating_add(*b))),
            (DbValue::U64(a), DbValue::U64(b)) => Ok(DbValue::U64(a.saturating_add(*b))),
            (DbValue::F64(a), DbValue::F64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() + b.to_f64())))
            }
            (DbValue::F64(a), DbValue::I64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() + (*b as f64))))
            }
            (DbValue::F64(a), DbValue::U64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() + (*b as f64))))
            }
            (DbValue::String(a), DbValue::String(b)) => {
                let mut s = a.clone();
                s.push_str(b);
                Ok(DbValue::String(s))
            }
            (DbValue::Bytes(a), DbValue::Bytes(b)) => {
                let mut v = a.clone();
                v.extend_from_slice(b);
                Ok(DbValue::Bytes(v))
            }
            (DbValue::VecI64(a), DbValue::VecI64(b)) => {
                let mut v = a.clone();
                v.extend_from_slice(b);
                Ok(DbValue::VecI64(v))
            }
            (DbValue::VecU64(a), DbValue::VecU64(b)) => {
                let mut v = a.clone();
                v.extend_from_slice(b);
                Ok(DbValue::VecU64(v))
            }
            (DbValue::VecF64(a), DbValue::VecF64(b)) => {
                let mut v = a.clone();
                v.extend_from_slice(b);
                Ok(DbValue::VecF64(v))
            }
            (DbValue::VecString(a), DbValue::VecString(b)) => {
                let mut v = a.clone();
                v.extend(b.iter().cloned());
                Ok(DbValue::VecString(v))
            }
            (DbValue::VecI64(a), DbValue::I64(b)) => {
                let mut v = a.clone();
                v.push(*b);
                Ok(DbValue::VecI64(v))
            }
            (DbValue::VecU64(a), DbValue::U64(b)) => {
                let mut v = a.clone();
                v.push(*b);
                Ok(DbValue::VecU64(v))
            }
            (DbValue::VecF64(a), DbValue::F64(b)) => {
                let mut v = a.clone();
                v.push(*b);
                Ok(DbValue::VecF64(v))
            }
            (DbValue::VecString(a), DbValue::String(b)) => {
                let mut v = a.clone();
                v.push(b.clone());
                Ok(DbValue::VecString(v))
            }
            (DbValue::VecDbValue(a), DbValue::VecDbValue(b)) => {
                let mut v = a.clone();
                v.extend(b.iter().cloned());
                Ok(DbValue::VecDbValue(v))
            }
            (DbValue::VecDbValue(a), other) => {
                let mut v = a.clone();
                v.push(other.clone());
                Ok(DbValue::VecDbValue(v))
            }
            _ => Self::amend_type_error(self, other),
        }
    }

    /// Produces a new value by *removing* `other` from `self`.
    ///
    /// Numeric types saturate; strings have all occurrences removed;
    /// vector types drop the first matching element for each item in `other`.
    /// Bytes do not support removal and will return an error.
    pub fn amend_remove(&self, other: &DbValue) -> Result<DbValue, DbError> {
        match (self, other) {
            (DbValue::I64(a), DbValue::I64(b)) => Ok(DbValue::I64(a.saturating_sub(*b))),
            (DbValue::U64(a), DbValue::U64(b)) => Ok(DbValue::U64(a.saturating_sub(*b))),
            (DbValue::F64(a), DbValue::F64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() - b.to_f64())))
            }
            (DbValue::F64(a), DbValue::I64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() - (*b as f64))))
            }
            (DbValue::F64(a), DbValue::U64(b)) => {
                Ok(DbValue::F64(DbF64::from(a.to_f64() - (*b as f64))))
            }
            (DbValue::String(a), DbValue::String(b)) => {
                Ok(DbValue::String(a.replace(b.as_str(), "")))
            }
            (DbValue::Bytes(_), DbValue::Bytes(_)) => Err(DbError::db(
                DbErrorType::TypeError,
                "Amend remove is not supported for bytes.".to_string(),
            )),
            (DbValue::VecI64(a), DbValue::VecI64(b)) => {
                Ok(DbValue::VecI64(Self::vec_remove_first(a, b)))
            }
            (DbValue::VecU64(a), DbValue::VecU64(b)) => {
                Ok(DbValue::VecU64(Self::vec_remove_first(a, b)))
            }
            (DbValue::VecF64(a), DbValue::VecF64(b)) => {
                Ok(DbValue::VecF64(Self::vec_remove_first(a, b)))
            }
            (DbValue::VecString(a), DbValue::VecString(b)) => {
                Ok(DbValue::VecString(Self::vec_remove_first(a, b)))
            }
            (DbValue::VecI64(a), DbValue::I64(b)) => Ok(DbValue::VecI64(Self::vec_remove_first(
                a,
                std::slice::from_ref(b),
            ))),
            (DbValue::VecU64(a), DbValue::U64(b)) => Ok(DbValue::VecU64(Self::vec_remove_first(
                a,
                std::slice::from_ref(b),
            ))),
            (DbValue::VecF64(a), DbValue::F64(b)) => Ok(DbValue::VecF64(Self::vec_remove_first(
                a,
                std::slice::from_ref(b),
            ))),
            (DbValue::VecString(a), DbValue::String(b)) => Ok(DbValue::VecString(
                Self::vec_remove_first(a, std::slice::from_ref(b)),
            )),
            (DbValue::VecDbValue(a), DbValue::VecDbValue(b)) => {
                Ok(DbValue::VecDbValue(Self::vec_remove_first(a, b)))
            }
            (DbValue::VecDbValue(a), other) => Ok(DbValue::VecDbValue(Self::vec_remove_first(
                a,
                std::slice::from_ref(other),
            ))),
            _ => Self::amend_type_error(self, other),
        }
    }

    fn vec_remove_first<T: PartialEq + Clone>(source: &[T], to_remove: &[T]) -> Vec<T> {
        let mut result = source.to_vec();
        for item in to_remove {
            if let Some(pos) = result.iter().position(|x| x == item) {
                result.remove(pos);
            }
        }
        result
    }

    /// Applies bitwise `op` (AND / OR / XOR) between `self` and `other`.
    ///
    /// Supported for integer and byte-array values. When the types are not
    /// bitwise-compatible it falls back to [`amend_add`](Self::amend_add) if
    /// `add_fallback` is `true`, otherwise to [`amend_remove`](Self::amend_remove).
    pub fn amend_bitwise(
        &self,
        other: &DbValue,
        op: &BitwiseOp,
        add_fallback: bool,
    ) -> Result<DbValue, DbError> {
        match (self, other) {
            (DbValue::I64(a), DbValue::I64(b)) => Ok(DbValue::I64(Self::bitwise_i64(*a, *b, op))),
            (DbValue::I64(a), DbValue::U64(b)) => {
                Ok(DbValue::I64(Self::bitwise_i64(*a, *b as i64, op)))
            }
            (DbValue::U64(a), DbValue::U64(b)) => Ok(DbValue::U64(Self::bitwise_u64(*a, *b, op))),
            (DbValue::U64(a), DbValue::I64(b)) => {
                Ok(DbValue::U64(Self::bitwise_u64(*a, *b as u64, op)))
            }
            (DbValue::Bytes(a), DbValue::Bytes(b)) => {
                Ok(DbValue::Bytes(Self::bitwise_bytes(a, b, op)))
            }
            _ => {
                if add_fallback {
                    self.amend_add(other)
                } else {
                    self.amend_remove(other)
                }
            }
        }
    }

    fn bitwise_i64(a: i64, b: i64, op: &BitwiseOp) -> i64 {
        match op {
            BitwiseOp::And => a & b,
            BitwiseOp::Or => a | b,
            BitwiseOp::Xor => a ^ b,
        }
    }

    fn bitwise_u64(a: u64, b: u64, op: &BitwiseOp) -> u64 {
        match op {
            BitwiseOp::And => a & b,
            BitwiseOp::Or => a | b,
            BitwiseOp::Xor => a ^ b,
        }
    }

    fn bitwise_bytes(a: &[u8], b: &[u8], op: &BitwiseOp) -> Vec<u8> {
        let len = a.len().max(b.len());
        let mut result = Vec::with_capacity(len);
        for i in 0..len {
            let x = if i < a.len() { a[i] } else { 0 };
            let y = if i < b.len() { b[i] } else { 0 };
            result.push(match op {
                BitwiseOp::And => x & y,
                BitwiseOp::Or => x | y,
                BitwiseOp::Xor => x ^ y,
            });
        }
        result
    }

    fn amend_type_error<T>(existing: &DbValue, other: &DbValue) -> Result<T, DbError> {
        Err(DbError::db(
            DbErrorType::TypeError,
            format!(
                "Cannot amend '{}' with '{}'.",
                existing.type_name(),
                other.type_name()
            ),
        ))
    }

    fn type_name(&self) -> &'static str {
        match self {
            DbValue::Bytes(_) => "bytes",
            DbValue::I64(_) => "i64",
            DbValue::U64(_) => "u64",
            DbValue::F64(_) => "f64",
            DbValue::String(_) => "string",
            DbValue::VecI64(_) => "vec<i64>",
            DbValue::VecU64(_) => "vec<u64>",
            DbValue::VecF64(_) => "vec<f64>",
            DbValue::VecString(_) => "vec<string>",
            DbValue::VecDbValue(_) => "vec<db_value>",
            DbValue::None => "none",
        }
    }

    #[track_caller]
    fn lossy_f64_error<T>(value: impl Display) -> Result<T, DbError> {
        Err(DbError::db(
            DbErrorType::TypeError,
            format!(
                "Cannot convert '{value}' to 'f64' without loss (|value| must not exceed 2^53)."
            ),
        ))
    }

    fn type_error<T>(from: &str, to: &str) -> Result<T, DbError> {
        Err(DbError::db(
            DbErrorType::TypeError,
            format!("Cannot convert '{from}' to '{to}'."),
        ))
    }
}

impl Default for DbValue {
    fn default() -> Self {
        Self::I64(0)
    }
}

/// Converts the path to `String`. The conversion is lossy by design:
/// a path that is not valid UTF-8 has its invalid sequences replaced with
/// `U+FFFD` (see `Path::to_string_lossy`) and will not round trip.
impl From<PathBuf> for DbValue {
    fn from(value: PathBuf) -> Self {
        (&value).into()
    }
}

/// Converts the path to `String`. The conversion is lossy by design:
/// a path that is not valid UTF-8 has its invalid sequences replaced with
/// `U+FFFD` (see `Path::to_string_lossy`) and will not round trip.
impl From<&PathBuf> for DbValue {
    fn from(value: &PathBuf) -> Self {
        DbValue::String(value.to_string_lossy().to_string())
    }
}

impl From<SystemTime> for DbValue {
    fn from(value: SystemTime) -> Self {
        DbValue::Bytes(<SystemTime as AgdbSerialize>::serialize(&value))
    }
}

impl From<SocketAddr> for DbValue {
    fn from(value: SocketAddr) -> Self {
        DbValue::String(value.to_string())
    }
}

impl From<IpAddr> for DbValue {
    fn from(value: IpAddr) -> Self {
        DbValue::String(value.to_string())
    }
}

impl From<f32> for DbValue {
    fn from(value: f32) -> Self {
        DbValue::F64(value.into())
    }
}

impl From<f64> for DbValue {
    fn from(value: f64) -> Self {
        DbValue::F64(value.into())
    }
}

impl From<DbF64> for DbValue {
    fn from(value: DbF64) -> Self {
        DbValue::F64(value)
    }
}

impl From<i32> for DbValue {
    fn from(value: i32) -> Self {
        DbValue::I64(value.into())
    }
}

impl From<i64> for DbValue {
    fn from(value: i64) -> Self {
        DbValue::I64(value)
    }
}

impl From<u32> for DbValue {
    fn from(value: u32) -> Self {
        DbValue::U64(value.into())
    }
}

impl From<u64> for DbValue {
    fn from(value: u64) -> Self {
        DbValue::U64(value)
    }
}

impl From<usize> for DbValue {
    fn from(value: usize) -> Self {
        DbValue::U64(value as u64)
    }
}

impl From<String> for DbValue {
    fn from(value: String) -> Self {
        DbValue::String(value)
    }
}

impl From<&String> for DbValue {
    fn from(value: &String) -> Self {
        DbValue::String(value.clone())
    }
}

impl From<&str> for DbValue {
    fn from(value: &str) -> Self {
        DbValue::String(value.to_string())
    }
}

impl From<bool> for DbValue {
    fn from(value: bool) -> Self {
        DbValue::U64(if value { 1 } else { 0 })
    }
}

/// A numerical id becomes [`DbValue::I64`] and an alias
/// [`DbValue::String`], so the value of an alias is the
/// same as that of a string. It lets an element id be
/// given as a value, e.g. under the `db_id` key.
///
/// ```
/// use agdb::{DbId, DbValue, QueryId};
///
/// assert_eq!(DbValue::from(QueryId::Id(DbId(1))), DbValue::I64(1));
/// assert_eq!(DbValue::from(QueryId::from("alias")), DbValue::from("alias"));
/// ```
impl From<QueryId> for DbValue {
    fn from(id: QueryId) -> Self {
        match id {
            QueryId::Id(db_id) => DbValue::I64(db_id.0),
            QueryId::Alias(alias) => DbValue::String(alias),
        }
    }
}

impl From<Vec<u8>> for DbValue {
    fn from(value: Vec<u8>) -> Self {
        DbValue::Bytes(value)
    }
}

impl From<Vec<i64>> for DbValue {
    fn from(value: Vec<i64>) -> Self {
        DbValue::VecI64(value)
    }
}

impl From<Vec<i32>> for DbValue {
    fn from(value: Vec<i32>) -> Self {
        DbValue::VecI64(value.into_iter().map(|x| x.into()).collect())
    }
}

impl From<Vec<u64>> for DbValue {
    fn from(value: Vec<u64>) -> Self {
        DbValue::VecU64(value)
    }
}

impl From<Vec<u32>> for DbValue {
    fn from(value: Vec<u32>) -> Self {
        DbValue::VecU64(value.into_iter().map(|x| x.into()).collect())
    }
}

impl From<Vec<usize>> for DbValue {
    fn from(value: Vec<usize>) -> Self {
        DbValue::VecU64(value.into_iter().map(|x| x as u64).collect())
    }
}

impl From<Vec<f64>> for DbValue {
    fn from(value: Vec<f64>) -> Self {
        DbValue::VecF64(value.into_iter().map(DbF64::from).collect())
    }
}

impl From<Vec<f32>> for DbValue {
    fn from(value: Vec<f32>) -> Self {
        DbValue::VecF64(value.into_iter().map(DbF64::from).collect())
    }
}

impl From<Vec<DbF64>> for DbValue {
    fn from(value: Vec<DbF64>) -> Self {
        DbValue::VecF64(value)
    }
}

impl From<Vec<String>> for DbValue {
    fn from(value: Vec<String>) -> Self {
        DbValue::VecString(value)
    }
}

impl From<Vec<&str>> for DbValue {
    fn from(value: Vec<&str>) -> Self {
        DbValue::VecString(value.into_iter().map(|s| s.to_string()).collect())
    }
}

impl From<Vec<bool>> for DbValue {
    fn from(value: Vec<bool>) -> Self {
        DbValue::VecU64(value.into_iter().map(|b| if b { 1 } else { 0 }).collect())
    }
}

impl From<&[u8]> for DbValue {
    fn from(value: &[u8]) -> Self {
        DbValue::Bytes(value.to_vec())
    }
}

impl From<&[i64]> for DbValue {
    fn from(value: &[i64]) -> Self {
        DbValue::VecI64(value.to_vec())
    }
}

impl From<&[i32]> for DbValue {
    fn from(value: &[i32]) -> Self {
        DbValue::VecI64(value.iter().map(|x| *x as i64).collect())
    }
}

impl From<&[u64]> for DbValue {
    fn from(value: &[u64]) -> Self {
        DbValue::VecU64(value.to_vec())
    }
}

impl From<&[u32]> for DbValue {
    fn from(value: &[u32]) -> Self {
        DbValue::VecU64(value.iter().map(|x| *x as u64).collect())
    }
}

impl From<&[usize]> for DbValue {
    fn from(value: &[usize]) -> Self {
        DbValue::VecU64(value.iter().map(|x| *x as u64).collect())
    }
}

impl From<&[f64]> for DbValue {
    fn from(value: &[f64]) -> Self {
        DbValue::VecF64(value.iter().map(|f| DbF64::from(*f)).collect())
    }
}

impl From<&[f32]> for DbValue {
    fn from(value: &[f32]) -> Self {
        DbValue::VecF64(value.iter().map(|f| DbF64::from(*f)).collect())
    }
}

impl From<&[DbF64]> for DbValue {
    fn from(value: &[DbF64]) -> Self {
        DbValue::VecF64(value.to_vec())
    }
}

impl From<&[String]> for DbValue {
    fn from(value: &[String]) -> Self {
        DbValue::VecString(value.to_vec())
    }
}

impl From<&[&str]> for DbValue {
    fn from(value: &[&str]) -> Self {
        DbValue::VecString(value.iter().map(|s| s.to_string()).collect())
    }
}

impl From<&[bool]> for DbValue {
    fn from(value: &[bool]) -> Self {
        DbValue::VecU64(value.iter().map(|b| if *b { 1 } else { 0 }).collect())
    }
}

impl<const N: usize> From<[u8; N]> for DbValue {
    fn from(value: [u8; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[i32; N]> for DbValue {
    fn from(value: [i32; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[i64; N]> for DbValue {
    fn from(value: [i64; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[u64; N]> for DbValue {
    fn from(value: [u64; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[u32; N]> for DbValue {
    fn from(value: [u32; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[usize; N]> for DbValue {
    fn from(value: [usize; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[f32; N]> for DbValue {
    fn from(value: [f32; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[f64; N]> for DbValue {
    fn from(value: [f64; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[DbF64; N]> for DbValue {
    fn from(value: [DbF64; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[String; N]> for DbValue {
    fn from(value: [String; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[&str; N]> for DbValue {
    fn from(value: [&str; N]) -> Self {
        value.as_slice().into()
    }
}

impl<const N: usize> From<[bool; N]> for DbValue {
    fn from(value: [bool; N]) -> Self {
        value.as_slice().into()
    }
}

/// Converts a vector of values into the matching vector variant. The type of
/// the first element decides: if it is `I64`, `U64`, `F64` or `String` and every
/// other element converts to that type (`to_i64`, `to_u64`, `to_f64`, `string`)
/// the result is `VecI64`, `VecU64`, `VecF64` or `VecString`, so e.g.
/// `[I64(1), U64(2)]` becomes `VecI64` but `[U64(2), I64(1)]` becomes `VecU64`.
/// Otherwise (empty, or an element that does not convert) the result is
/// `VecDbValue` keeping each value as is. Note that this coercion is
/// decided by the first element and may surprise users of other languages
/// where such a list is considered heterogeneous.
impl<T: Into<DbValue> + DbTypeMarker> From<Vec<T>> for DbValue {
    fn from(value: Vec<T>) -> Self {
        let db_values = value
            .into_iter()
            .map(|v| v.into())
            .collect::<Vec<DbValue>>();

        // WHY: a value type may convert to different variants, then the vector stays heterogeneous.
        let uniform = match db_values.first() {
            Some(DbValue::I64(_)) => db_values
                .iter()
                .map(DbValue::to_i64)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(DbValue::VecI64),
            Some(DbValue::U64(_)) => db_values
                .iter()
                .map(DbValue::to_u64)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(DbValue::VecU64),
            Some(DbValue::F64(_)) => db_values
                .iter()
                .map(DbValue::to_f64)
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(DbValue::VecF64),
            Some(DbValue::String(_)) => db_values
                .iter()
                .map(|v| v.string().cloned())
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(DbValue::VecString),
            _ => None,
        };

        uniform.unwrap_or(DbValue::VecDbValue(db_values))
    }
}

impl<T: Into<DbValue> + Clone + DbTypeMarker> From<&[T]> for DbValue {
    fn from(value: &[T]) -> Self {
        value.to_vec().into()
    }
}

impl<T: Into<DbValue>> From<Vec<T>> for DbValues {
    fn from(value: Vec<T>) -> Self {
        DbValues(value.into_iter().map(|v| v.into()).collect())
    }
}

impl<T: Into<DbValue> + Clone> From<&Vec<T>> for DbValues {
    fn from(value: &Vec<T>) -> Self {
        value.as_slice().into()
    }
}

impl<T: Into<DbValue> + Clone> From<&[T]> for DbValues {
    fn from(value: &[T]) -> Self {
        DbValues(value.iter().map(|v| v.clone().into()).collect())
    }
}

impl<T: Into<DbValue> + Clone, const N: usize> From<[T; N]> for DbValues {
    fn from(value: [T; N]) -> Self {
        value.as_slice().into()
    }
}

impl From<u64> for DbValues {
    fn from(value: u64) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<u32> for DbValues {
    fn from(value: u32) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<usize> for DbValues {
    fn from(value: usize) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<i64> for DbValues {
    fn from(value: i64) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<i32> for DbValues {
    fn from(value: i32) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<f64> for DbValues {
    fn from(value: f64) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<f32> for DbValues {
    fn from(value: f32) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<DbF64> for DbValues {
    fn from(value: DbF64) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<&str> for DbValues {
    fn from(value: &str) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<&String> for DbValues {
    fn from(value: &String) -> Self {
        DbValues(vec![value.into()])
    }
}

impl From<String> for DbValues {
    fn from(value: String) -> Self {
        DbValues(vec![value.into()])
    }
}

impl TryFrom<DbValue> for PathBuf {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(PathBuf::from(value.string()?))
    }
}

impl TryFrom<DbValue> for SystemTime {
    type Error = DbError;

    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        SystemTime::deserialize(value.bytes()?)
    }
}

impl TryFrom<DbValue> for SocketAddr {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        value.string()?.parse::<SocketAddr>().map_err(|e| {
            DbError::db(
                DbErrorType::TypeError,
                format!("Cannot convert string to SocketAddr: {e}"),
            )
        })
    }
}

impl TryFrom<DbValue> for IpAddr {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        value.string()?.parse::<IpAddr>().map_err(|e| {
            DbError::db(
                DbErrorType::TypeError,
                format!("Cannot convert string to IpAddr: {e}"),
            )
        })
    }
}

impl TryFrom<DbValue> for Vec<u8> {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.bytes()?.to_vec())
    }
}

impl TryFrom<DbValue> for u64 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        value.to_u64()
    }
}

impl TryFrom<DbValue> for u32 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.to_u64()?.try_into()?)
    }
}

impl TryFrom<DbValue> for i64 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        value.to_i64()
    }
}

impl TryFrom<DbValue> for i32 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.to_i64()?.try_into()?)
    }
}

impl TryFrom<DbValue> for f64 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.to_f64()?.to_f64())
    }
}

impl TryFrom<DbValue> for f32 {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.to_f64()?.to_f64() as f32)
    }
}

impl TryFrom<DbValue> for String {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        Ok(value.string()?.clone())
    }
}

impl TryFrom<DbValue> for bool {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        value.to_bool()
    }
}

impl<T: TryFrom<DbValue, Error = DbError>> TryFrom<DbValue> for Vec<T> {
    type Error = DbError;

    #[track_caller]
    fn try_from(value: DbValue) -> Result<Self, Self::Error> {
        let db_values: Vec<DbValue> = match value {
            DbValue::VecI64(v) => Ok(v.into_iter().map(DbValue::from).collect()),
            DbValue::VecU64(v) => Ok(v.into_iter().map(DbValue::from).collect()),
            DbValue::VecF64(v) => Ok(v.into_iter().map(DbValue::from).collect()),
            DbValue::VecString(v) => Ok(v.into_iter().map(DbValue::from).collect()),
            DbValue::VecDbValue(v) => Ok(v),
            DbValue::Bytes(v) => {
                if v.is_empty() {
                    Ok(vec![])
                } else {
                    crate::AgdbSerialize::deserialize(&v).map_err(|mut e| {
                        e.description = format!(
                            "Cannot convert 'bytes' to 'vec<db_value>': {}",
                            e.description
                        );
                        e
                    })
                }
            }
            DbValue::I64(_) => DbValue::type_error("i64", "vec<db_value>"),
            DbValue::U64(_) => DbValue::type_error("u64", "vec<db_value>"),
            DbValue::F64(_) => DbValue::type_error("f64", "vec<db_value>"),
            DbValue::String(_) => DbValue::type_error("string", "vec<db_value>"),
            DbValue::None => DbValue::type_error("none", "vec<db_value>"),
        }?;
        db_values
            .into_iter()
            .map(|v| v.try_into())
            .collect::<Result<Vec<T>, Self::Error>>()
    }
}

impl Display for DbValue {
    fn fmt(&self, f: &mut Formatter<'_>) -> DisplayResult {
        match self {
            DbValue::Bytes(v) => write!(f, "{}", String::from_utf8_lossy(v)),
            DbValue::I64(v) => write!(f, "{v}"),
            DbValue::U64(v) => write!(f, "{v}"),
            DbValue::F64(v) => write!(f, "{}", v.to_f64()),
            DbValue::String(v) => write!(f, "{v}"),
            DbValue::VecI64(v) => write!(
                f,
                "[{}]",
                v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
            DbValue::VecU64(v) => write!(
                f,
                "[{}]",
                v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
            DbValue::VecF64(v) => write!(
                f,
                "[{}]",
                v.iter()
                    .map(|x| x.to_f64().to_string())
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
            DbValue::VecString(v) => write!(f, "[{}]", v.join(", ")),
            DbValue::VecDbValue(v) => write!(
                f,
                "[{}]",
                v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
            DbValue::None => Ok(()),
        }
    }
}

impl StableHash for DbValue {
    fn stable_hash(&self) -> u64 {
        match self {
            DbValue::Bytes(value) => value.stable_hash(),
            DbValue::I64(value) => value.stable_hash(),
            DbValue::U64(value) => value.stable_hash(),
            DbValue::F64(value) => value.stable_hash(),
            DbValue::String(value) => value.stable_hash(),
            DbValue::VecI64(value) => value.stable_hash(),
            DbValue::VecU64(value) => value.stable_hash(),
            DbValue::VecF64(value) => value.stable_hash(),
            DbValue::VecString(value) => value.stable_hash(),
            DbValue::VecDbValue(value) => value.stable_hash(),
            DbValue::None => u64::MAX,
        }
    }
}

/// Enables `PathBuf` to be stored as a vector in the database by marking it with the `DbTypeMarker` trait.
impl DbTypeMarker for PathBuf {}

/// Enables `SystemTime` to be stored as a vector in the database by marking it with the `DbTypeMarker` trait.
impl DbTypeMarker for SystemTime {}

/// Enables `SocketAddr` to be stored as a vector in the database by marking it with the `DbTypeMarker` trait.
impl DbTypeMarker for SocketAddr {}

/// Enables `IpAddr` to be stored as a vector in the database by marking it with the `DbTypeMarker` trait.
impl DbTypeMarker for IpAddr {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::collections::HashSet;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::net::IpAddr;
    use std::net::SocketAddr;
    use std::time::Duration;

    #[derive(Clone)]
    enum TestEnumString {
        A,
        B,
    }

    impl DbTypeMarker for TestEnumString {}

    impl From<TestEnumString> for DbValue {
        fn from(value: TestEnumString) -> Self {
            match value {
                TestEnumString::A => DbValue::from("A"),
                TestEnumString::B => DbValue::from("B"),
            }
        }
    }

    #[derive(Clone)]
    struct Wrapped(DbValue);

    impl DbTypeMarker for Wrapped {}

    impl From<Wrapped> for DbValue {
        fn from(value: Wrapped) -> Self {
            value.0
        }
    }

    fn wrapped(values: Vec<DbValue>) -> Vec<Wrapped> {
        values.into_iter().map(Wrapped).collect()
    }

    const SAMPLE_NAMES: [&str; 11] = [
        "bytes",
        "i64",
        "u64",
        "f64",
        "string",
        "vec<i64>",
        "vec<u64>",
        "vec<f64>",
        "vec<string>",
        "vec<db_value>",
        "none",
    ];

    fn samples() -> Vec<DbValue> {
        vec![
            DbValue::Bytes(vec![1, 2]),
            DbValue::I64(1),
            DbValue::U64(2),
            DbValue::F64(1.5.into()),
            DbValue::String("s".to_string()),
            DbValue::VecI64(vec![1]),
            DbValue::VecU64(vec![2]),
            DbValue::VecF64(vec![1.5.into()]),
            DbValue::VecString(vec!["s".to_string()]),
            DbValue::VecDbValue(vec![DbValue::I64(1)]),
            DbValue::None,
        ]
    }

    fn type_error(from: &str, to: &str) -> DbError {
        DbError::db(
            DbErrorType::TypeError,
            format!("Cannot convert '{from}' to '{to}'."),
        )
    }

    fn amend_error(existing: &str, other: &str) -> DbError {
        DbError::db(
            DbErrorType::TypeError,
            format!("Cannot amend '{existing}' with '{other}'."),
        )
    }

    fn assert_accessor(
        target: &str,
        ok: &[&str],
        accessor: impl Fn(&DbValue) -> Result<(), DbError>,
    ) {
        for (name, sample) in SAMPLE_NAMES.iter().zip(samples()) {
            let expected = if ok.contains(name) {
                Ok(())
            } else {
                Err(type_error(name, target))
            };

            assert_eq!(accessor(&sample), expected, "{name} -> {target}");
        }
    }

    fn hash_of(value: &DbValue) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    fn ints(values: &[i64]) -> DbValue {
        DbValue::VecI64(values.to_vec())
    }

    fn uints(values: &[u64]) -> DbValue {
        DbValue::VecU64(values.to_vec())
    }

    fn floats(values: &[f64]) -> DbValue {
        DbValue::VecF64(values.iter().map(|v| DbF64::from(*v)).collect())
    }

    fn strings(values: &[&str]) -> DbValue {
        DbValue::VecString(values.iter().map(|v| v.to_string()).collect())
    }

    fn nested(values: Vec<DbValue>) -> DbValue {
        DbValue::VecDbValue(values)
    }

    mod db_value {
        use super::*;

        #[test]
        fn db_value_debug_should_name_variant_and_payload() {
            assert_eq!(format!("{:?}", DbValue::from("")), "String(\"\")");
            assert_eq!(format!("{:?}", DbValue::from(1)), "I64(1)");
            assert_eq!(format!("{:?}", DbValue::from(1_u64)), "U64(1)");
            assert_eq!(format!("{:?}", DbValue::from(vec![1_u8])), "Bytes([1])");
            assert_eq!(format!("{:?}", DbValue::from(1.5)), "F64(DbF64(1.5))");
            assert_eq!(format!("{:?}", DbValue::from(vec![1_i64])), "VecI64([1])");
            assert_eq!(format!("{:?}", DbValue::from(vec![1_u64])), "VecU64([1])");
            assert_eq!(
                format!("{:?}", DbValue::from(vec![1.5])),
                "VecF64([DbF64(1.5)])"
            );
            assert_eq!(
                format!("{:?}", DbValue::from(vec!["a"])),
                "VecString([\"a\"])"
            );
            assert_eq!(
                format!("{:?}", nested(vec![DbValue::None])),
                "VecDbValue([None])"
            );
            assert_eq!(format!("{:?}", DbValue::None), "None");
        }

        #[test]
        fn db_value_clone_should_equal_original_for_every_variant() {
            for sample in samples() {
                assert_eq!(sample.clone(), sample);
            }
        }

        #[test]
        fn db_value_clone_should_be_independent_of_original() {
            let original = nested(vec![DbValue::from("a")]);
            let clone = original.clone();

            assert_eq!(original, clone);
            assert_ne!(
                original.vec_db_value().unwrap().as_ptr(),
                clone.vec_db_value().unwrap().as_ptr()
            );
        }

        #[test]
        fn db_value_eq_should_compare_variant_and_payload() {
            assert_eq!(DbValue::from(vec![1_u8]), DbValue::from(vec![1_u8]));
            assert_eq!(DbValue::from(1.0_f64), DbValue::from(1.0_f64));
            assert_eq!(DbValue::from(1_i64), DbValue::from(1_i64));
            assert_eq!(DbValue::from(1_u64), DbValue::from(1_u64));
            assert_eq!(
                DbValue::from("Hello".to_string()),
                DbValue::from("Hello".to_string())
            );
            assert_eq!(DbValue::from(vec![1.0_f64]), DbValue::from(vec![1.0_f64]));
            assert_eq!(DbValue::from(vec![1_i64]), DbValue::from(vec![1_i64]));
            assert_eq!(DbValue::from(vec![1_u64]), DbValue::from(vec![1_u64]));
            assert_eq!(
                DbValue::from(vec!["Hello".to_string()]),
                DbValue::from(vec!["Hello".to_string()])
            );
            assert_eq!(DbValue::None, DbValue::None);
        }

        #[test]
        fn db_value_eq_should_distinguish_variants_with_same_number() {
            assert_ne!(DbValue::I64(1), DbValue::U64(1));
            assert_ne!(DbValue::I64(1), DbValue::F64(1.0.into()));
            assert_ne!(DbValue::U64(1), DbValue::F64(1.0.into()));
            assert_ne!(DbValue::Bytes(vec![]), DbValue::String(String::new()));
            assert_ne!(DbValue::Bytes(vec![]), DbValue::None);
            assert_ne!(ints(&[]), uints(&[]));
            assert_ne!(ints(&[]), nested(vec![]));
            assert_ne!(strings(&[]), nested(vec![]));
        }

        #[test]
        fn db_value_eq_should_be_reflexive_for_nan_and_distinguish_negative_zero() {
            assert_eq!(DbValue::from(f64::NAN), DbValue::from(f64::NAN));
            assert_ne!(DbValue::from(0.0), DbValue::from(-0.0));
            assert_eq!(floats(&[f64::NAN]), floats(&[f64::NAN]));
        }

        #[test]
        fn db_value_hash_should_collect_into_set() {
            let mut set = HashSet::<DbValue>::new();

            for sample in samples().into_iter().chain(samples()) {
                set.insert(sample);
            }

            assert_eq!(set.len(), 11);
        }

        #[test]
        fn db_value_hash_should_be_equal_for_equal_values() {
            for (left, right) in samples().into_iter().zip(samples()) {
                assert_eq!(hash_of(&left), hash_of(&right));
            }
        }

        #[test]
        fn db_value_hash_should_distinguish_variants_and_values() {
            let hashes: HashSet<u64> = samples().iter().map(hash_of).collect();

            assert_eq!(hashes.len(), 11);
            assert_ne!(hash_of(&DbValue::I64(1)), hash_of(&DbValue::U64(1)));
            assert_ne!(hash_of(&DbValue::I64(1)), hash_of(&DbValue::I64(2)));
            assert_ne!(hash_of(&DbValue::from(0.0)), hash_of(&DbValue::from(-0.0)));
        }

        #[test]
        fn db_value_ord_should_follow_variant_declaration_order() {
            let samples = samples();

            for (i, left) in samples.iter().enumerate() {
                for (j, right) in samples.iter().enumerate() {
                    assert_eq!(left.cmp(right), i.cmp(&j), "{left:?} vs {right:?}");
                    assert_eq!(left.partial_cmp(right), Some(i.cmp(&j)));
                }
            }
        }

        #[test]
        fn db_value_ord_should_ignore_payload_across_variants() {
            assert!(DbValue::Bytes(vec![255; 10]) < DbValue::I64(i64::MIN));
            assert!(DbValue::I64(i64::MAX) < DbValue::U64(0));
            assert!(DbValue::U64(u64::MAX) < DbValue::F64(f64::NEG_INFINITY.into()));
            assert!(DbValue::F64(f64::NAN.into()) < DbValue::String(String::new()));
            assert!(DbValue::VecDbValue(vec![DbValue::None]) < DbValue::None);
        }

        #[test]
        fn db_value_ord_should_compare_equal_values_as_equal() {
            assert_eq!(DbValue::from("").cmp(&DbValue::from("")), Ordering::Equal);
            assert_eq!(DbValue::None.cmp(&DbValue::None), Ordering::Equal);

            for sample in samples() {
                assert_eq!(sample.cmp(&sample.clone()), Ordering::Equal);
            }
        }

        #[test]
        fn db_value_ord_should_compare_payload_within_variant() {
            assert!(DbValue::I64(-1) < DbValue::I64(0));
            assert!(DbValue::I64(i64::MIN) < DbValue::I64(i64::MAX));
            assert!(DbValue::U64(1) < DbValue::U64(u64::MAX));
            assert!(DbValue::from("a") < DbValue::from("b"));
            assert!(DbValue::from("a") < DbValue::from("aa"));
            assert!(DbValue::from("") < DbValue::from("a"));
            assert!(DbValue::from("Z") < DbValue::from("a"));
            assert!(DbValue::Bytes(vec![1]) < DbValue::Bytes(vec![1, 0]));
            assert!(DbValue::Bytes(vec![1, 255]) < DbValue::Bytes(vec![2]));
            assert!(ints(&[1, 2]) < ints(&[1, 3]));
            assert!(ints(&[]) < ints(&[i64::MIN]));
            assert!(uints(&[2]) < uints(&[10]));
            assert!(floats(&[1.0, 2.0]) < floats(&[1.0, 2.5]));
            assert!(strings(&["a", "z"]) < strings(&["b"]));
            assert!(nested(vec![DbValue::from(1_u64)]) < nested(vec![DbValue::from(2_u64)]));
            assert!(nested(vec![]) < nested(vec![DbValue::None]));
        }

        #[test]
        fn db_value_ord_should_use_total_order_for_floats() {
            let ordered = [
                f64::NEG_INFINITY,
                -1.0,
                -0.0,
                0.0,
                1.0,
                f64::INFINITY,
                f64::NAN,
            ];

            for window in ordered.windows(2) {
                assert!(DbValue::from(window[0]) < DbValue::from(window[1]));
            }
        }

        #[test]
        fn db_value_partial_ord_should_sort_values() {
            let mut vec = vec![
                DbValue::from(1.1_f64),
                DbValue::from(1.3_f64),
                DbValue::from(-3.333_f64),
            ];

            vec.sort();

            assert_eq!(
                vec,
                vec![
                    DbValue::from(-3.333_f64),
                    DbValue::from(1.1_f64),
                    DbValue::from(1.3_f64)
                ]
            );
        }

        #[test]
        fn db_value_partial_ord_should_sort_mixed_variants_by_variant_first() {
            let mut vec = vec![
                DbValue::None,
                DbValue::from("a"),
                DbValue::from(5_u64),
                DbValue::from(7),
                DbValue::from(vec![1_u8]),
            ];

            vec.sort();

            assert_eq!(
                vec,
                vec![
                    DbValue::from(vec![1_u8]),
                    DbValue::from(7),
                    DbValue::from(5_u64),
                    DbValue::from("a"),
                    DbValue::None,
                ]
            );
        }

        #[test]
        fn db_value_serialize_should_round_trip_every_variant() {
            for sample in samples().into_iter().chain([
                DbValue::Bytes(vec![]),
                DbValue::I64(i64::MIN),
                DbValue::U64(u64::MAX),
                DbValue::F64(f64::NAN.into()),
                DbValue::F64((-0.0).into()),
                DbValue::String(String::new()),
                DbValue::String("žluťoučký \u{1F600}".to_string()),
                ints(&[]),
                ints(&[i64::MIN, 0, i64::MAX]),
                uints(&[0, u64::MAX]),
                floats(&[f64::INFINITY, f64::NEG_INFINITY, f64::NAN]),
                strings(&["", "a\0b"]),
                nested(vec![]),
                nested(vec![
                    DbValue::None,
                    nested(vec![DbValue::from("deep"), DbValue::from(vec![1_u8])]),
                    DbValue::from(2.5),
                ]),
            ]) {
                let bytes = AgdbSerialize::serialize(&sample);

                assert_eq!(
                    bytes.len() as u64,
                    AgdbSerialize::serialized_size(&sample),
                    "{sample:?}"
                );
                assert_eq!(
                    <DbValue as AgdbSerialize>::deserialize(&bytes).unwrap(),
                    sample
                );
            }
        }

        #[test]
        fn db_value_deserialize_should_fail_on_empty_truncated_and_unknown_variant() {
            let sample = nested(vec![DbValue::from("abc"), DbValue::from(7_u64)]);
            let bytes = AgdbSerialize::serialize(&sample);

            assert!(<DbValue as AgdbSerialize>::deserialize(&[]).is_err());

            for len in 0..bytes.len() {
                assert!(
                    <DbValue as AgdbSerialize>::deserialize(&bytes[..len]).is_err(),
                    "len {len}"
                );
            }

            assert!(<DbValue as AgdbSerialize>::deserialize(&[0xFF; 32]).is_err());
        }

        #[test]
        fn db_value_deserialize_should_never_panic_on_mutated_bytes() {
            let sample = nested(vec![
                DbValue::from("abc"),
                ints(&[1, 2]),
                DbValue::None,
                DbValue::from(1.5),
            ]);
            let bytes = AgdbSerialize::serialize(&sample);

            for pos in 0..bytes.len() {
                for byte in [0_u8, 1, 0x7F, 0x80, 0xFF] {
                    let mut mutated = bytes.clone();
                    mutated[pos] = byte;

                    let _ = <DbValue as AgdbSerialize>::deserialize(&mutated);
                }
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn db_value_serde_should_round_trip_every_variant() {
            for sample in samples() {
                let json = serde_json::to_string(&sample).unwrap();

                assert_eq!(serde_json::from_str::<DbValue>(&json).unwrap(), sample);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn db_value_serde_should_use_variant_names_as_keys() {
            assert_eq!(
                serde_json::to_string(&DbValue::from("a")).unwrap(),
                "{\"String\":\"a\"}"
            );
            assert_eq!(serde_json::to_string(&DbValue::None).unwrap(), "\"None\"");
            assert_eq!(
                serde_json::to_string(&DbValue::I64(-1)).unwrap(),
                "{\"I64\":-1}"
            );
        }

        #[test]
        fn db_value_none_should_fail_conversions_and_store_inline() {
            let none = DbValue::None;
            let errors = [
                none.bytes().unwrap_err(),
                none.string().unwrap_err(),
                none.to_bool().unwrap_err(),
                none.to_f64().unwrap_err(),
                none.to_i64().unwrap_err(),
                none.to_u64().unwrap_err(),
                none.vec_f64().unwrap_err(),
                none.vec_i64().unwrap_err(),
                none.vec_u64().unwrap_err(),
                none.vec_string().unwrap_err(),
                none.vec_bool().unwrap_err(),
                Vec::<i64>::try_from(DbValue::None).unwrap_err(),
            ];
            let targets = [
                "bytes",
                "string",
                "bool",
                "f64",
                "i64",
                "u64",
                "vec<f64>",
                "vec<i64>",
                "vec<u64>",
                "vec<string>",
                "vec<bool>",
                "vec<db_value>",
            ];

            for (error, target) in errors.iter().zip(targets) {
                assert_eq!(
                    error.description,
                    format!("Cannot convert 'none' to '{target}'.")
                );
            }

            assert_eq!(
                none.amend_add(&1.into()).unwrap_err().description,
                "Cannot amend 'none' with 'i64'."
            );
            assert_eq!(none.to_string(), "");
            assert_eq!(none.stable_hash(), u64::MAX);
            assert!(DbValue::VecDbValue(vec![]) < none);
        }

        #[test]
        fn db_value_derive_should_convert_std_types_in_user_struct() {
            #[derive(agdb::DbValue, agdb::DbSerialize, PartialEq, Debug)]
            struct TestStruct {
                pathbuf: PathBuf,
                system_time: SystemTime,
                socket_addr: SocketAddr,
                ip_addr: IpAddr,
            }

            let original = TestStruct {
                pathbuf: PathBuf::from("/some/path"),
                system_time: SystemTime::now(),
                socket_addr: "127.0.0.1:1".parse().unwrap(),
                ip_addr: "::".parse().unwrap(),
            };

            let db_value: DbValue = (&original).into();

            let struct_back: TestStruct = db_value.try_into().unwrap();

            assert_eq!(original, struct_back);

            let bytes = AgdbSerialize::serialize(&original);

            assert_eq!(
                bytes.len() as u64,
                AgdbSerialize::serialized_size(&original)
            );
            assert_eq!(
                <TestStruct as AgdbSerialize>::deserialize(&bytes).unwrap(),
                original
            );
            assert!(TestStruct::try_from(DbValue::from(1)).is_err());

            for len in 0..bytes.len() {
                assert!(
                    <TestStruct as AgdbSerialize>::deserialize(&bytes[..len]).is_err(),
                    "len {len}"
                );
            }

            assert!(format!("{original:?}").contains("TestStruct"));
        }

        #[test]
        fn db_value_derive_should_reject_wrong_variant_in_user_struct() {
            #[derive(agdb::DbValue, agdb::DbSerialize, PartialEq, Debug)]
            struct TestStruct {
                value: u64,
            }

            let original = TestStruct { value: 7 };
            let value: DbValue = (&original).into();

            assert_eq!(TestStruct::try_from(value).unwrap(), original);

            let bytes = AgdbSerialize::serialize(&original);

            assert_eq!(
                bytes.len() as u64,
                AgdbSerialize::serialized_size(&original)
            );
            assert_eq!(
                <TestStruct as AgdbSerialize>::deserialize(&bytes).unwrap(),
                original
            );
            assert!(TestStruct::try_from(DbValue::from("not a struct")).is_err());
            assert!(TestStruct::try_from(DbValue::None).is_err());
            assert!(TestStruct::try_from(DbValue::Bytes(vec![])).is_err());
        }

        mod bytes {
            use super::*;

            #[test]
            fn bytes_should_return_reference_for_bytes_only() {
                assert_accessor("bytes", &["bytes"], |v| v.bytes().map(|_| ()));
                assert_eq!(DbValue::Bytes(vec![1, 2]).bytes().unwrap(), &vec![1, 2]);
                assert!(DbValue::Bytes(vec![]).bytes().unwrap().is_empty());
            }
        }

        mod string {
            use super::*;

            #[test]
            fn string_should_return_reference_for_string_only() {
                assert_accessor("string", &["string"], |v| v.string().map(|_| ()));
                assert_eq!(DbValue::from("").string().unwrap(), "");
                assert_eq!(DbValue::from("žluť").string().unwrap(), "žluť");
            }
        }

        mod to_bool {
            use super::*;

            #[test]
            fn to_bool_should_convert_scalars_only() {
                assert_accessor("bool", &["i64", "u64", "f64", "string"], |v| {
                    v.to_bool().map(|_| ())
                });
            }

            #[test]
            fn to_bool_integers_should_be_true_when_non_zero() {
                assert!(!DbValue::I64(0).to_bool().unwrap());
                assert!(DbValue::I64(1).to_bool().unwrap());
                assert!(DbValue::I64(-1).to_bool().unwrap());
                assert!(DbValue::I64(i64::MIN).to_bool().unwrap());
                assert!(!DbValue::U64(0).to_bool().unwrap());
                assert!(DbValue::U64(u64::MAX).to_bool().unwrap());
            }

            #[test]
            fn to_bool_float_should_be_false_for_both_zeros() {
                assert!(!DbValue::from(0.0).to_bool().unwrap());
                assert!(!DbValue::from(-0.0).to_bool().unwrap());
                assert!(DbValue::from(0.5).to_bool().unwrap());
                assert!(DbValue::from(f64::MIN_POSITIVE).to_bool().unwrap());
                assert!(DbValue::from(f64::INFINITY).to_bool().unwrap());
                assert!(DbValue::from(f64::NAN).to_bool().unwrap());
            }

            #[test]
            fn to_bool_string_should_be_true_only_for_true_and_one() {
                assert!(DbValue::from("true").to_bool().unwrap());
                assert!(DbValue::from("1").to_bool().unwrap());

                for s in ["", "false", "0", "True", "TRUE", " 1", "1 ", "yes", "2"] {
                    assert!(!DbValue::from(s).to_bool().unwrap(), "{s:?}");
                }
            }
        }

        mod to_f64 {
            use super::*;

            #[test]
            fn to_f64_should_convert_numbers_only() {
                assert_accessor("f64", &["i64", "u64", "f64"], |v| v.to_f64().map(|_| ()));
            }

            #[test]
            fn to_f64_should_keep_float_bit_for_bit() {
                for v in [0.0, -0.0, 1.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
                    let value = DbValue::from(v);

                    assert_eq!(value.to_f64().unwrap().to_f64().to_bits(), v.to_bits());
                }
            }

            #[test]
            fn to_f64_should_convert_integers_up_to_2_pow_53() {
                let max = 1_i64 << 53;

                for v in [0, 1, -7, i32::MIN.into(), i32::MAX.into(), max, -max] {
                    assert_eq!(DbValue::I64(v).to_f64().unwrap().to_f64(), v as f64);
                }
                for v in [0, 1, u32::MAX.into(), max as u64] {
                    assert_eq!(DbValue::U64(v).to_f64().unwrap().to_f64(), v as f64);
                }
            }

            #[test]
            fn to_f64_should_fail_for_integers_beyond_2_pow_53() {
                let beyond = (1_i64 << 53) + 1;

                for value in [
                    DbValue::I64(beyond),
                    DbValue::I64(-beyond),
                    DbValue::I64(i64::MIN),
                    DbValue::I64(i64::MAX),
                    DbValue::U64(beyond as u64),
                    DbValue::U64(u64::MAX),
                ] {
                    let error = value.to_f64().unwrap_err();

                    assert_eq!(error.ty, DbErrorType::TypeError);
                    assert!(error.description.starts_with("Cannot convert '"));
                    assert!(error.description.contains("to 'f64' without loss"));
                }
            }

            #[test]
            fn to_f64_should_report_the_offending_value() {
                let error = DbValue::I64(-9_007_199_254_740_993).to_f64().unwrap_err();

                assert!(error.description.contains("'-9007199254740993'"));
            }
        }

        mod to_i64 {
            use super::*;

            #[test]
            fn to_i64_should_convert_integers_only() {
                assert_accessor("i64", &["i64", "u64"], |v| v.to_i64().map(|_| ()));
            }

            #[test]
            fn to_i64_should_convert_u64_within_range() {
                assert_eq!(DbValue::I64(i64::MIN).to_i64().unwrap(), i64::MIN);
                assert_eq!(DbValue::I64(i64::MAX).to_i64().unwrap(), i64::MAX);
                assert_eq!(DbValue::U64(0).to_i64().unwrap(), 0);
                assert_eq!(DbValue::U64(i64::MAX as u64).to_i64().unwrap(), i64::MAX);
            }

            #[test]
            fn to_i64_should_fail_for_u64_above_i64_max() {
                let value = i64::MAX as u64 + 1;

                assert_eq!(
                    DbValue::U64(value).to_i64().unwrap_err().description,
                    i64::try_from(value).unwrap_err().to_string()
                );
                assert!(DbValue::U64(u64::MAX).to_i64().is_err());
            }
        }

        mod to_u64 {
            use super::*;

            #[test]
            fn to_u64_should_convert_integers_only() {
                assert_accessor("u64", &["i64", "u64"], |v| v.to_u64().map(|_| ()));
            }

            #[test]
            fn to_u64_should_convert_non_negative_i64() {
                assert_eq!(DbValue::I64(0).to_u64().unwrap(), 0);
                assert_eq!(DbValue::I64(i64::MAX).to_u64().unwrap(), i64::MAX as u64);
                assert_eq!(DbValue::U64(u64::MAX).to_u64().unwrap(), u64::MAX);
            }

            #[test]
            fn to_u64_should_fail_for_negative_i64() {
                assert_eq!(
                    DbValue::I64(-1).to_u64().unwrap_err().description,
                    u64::try_from(-1_i64).unwrap_err().to_string()
                );
                assert!(DbValue::I64(i64::MIN).to_u64().is_err());
            }
        }

        mod vec_f64 {
            use super::*;

            #[test]
            fn vec_f64_should_return_reference_for_vec_f64_only() {
                assert_accessor("vec<f64>", &["vec<f64>"], |v| v.vec_f64().map(|_| ()));
                assert_eq!(
                    floats(&[1.5, f64::NAN]).vec_f64().unwrap(),
                    &vec![DbF64::from(1.5), DbF64::from(f64::NAN)]
                );
                assert!(floats(&[]).vec_f64().unwrap().is_empty());
            }
        }

        mod vec_i64 {
            use super::*;

            #[test]
            fn vec_i64_should_return_reference_for_vec_i64_only() {
                assert_accessor("vec<i64>", &["vec<i64>"], |v| v.vec_i64().map(|_| ()));
                assert_eq!(ints(&[i64::MIN, 1]).vec_i64().unwrap(), &vec![i64::MIN, 1]);
                assert!(ints(&[]).vec_i64().unwrap().is_empty());
            }
        }

        mod vec_u64 {
            use super::*;

            #[test]
            fn vec_u64_should_return_reference_for_vec_u64_only() {
                assert_accessor("vec<u64>", &["vec<u64>"], |v| v.vec_u64().map(|_| ()));
                assert_eq!(uints(&[u64::MAX]).vec_u64().unwrap(), &vec![u64::MAX]);
                assert!(uints(&[]).vec_u64().unwrap().is_empty());
            }
        }

        mod vec_string {
            use super::*;

            #[test]
            fn vec_string_should_return_reference_for_vec_string_only() {
                assert_accessor("vec<string>", &["vec<string>"], |v| {
                    v.vec_string().map(|_| ())
                });
                assert_eq!(
                    strings(&["", "a"]).vec_string().unwrap(),
                    &vec![String::new(), "a".to_string()]
                );
                assert!(strings(&[]).vec_string().unwrap().is_empty());
            }
        }

        mod vec_db_value {
            use super::*;

            #[test]
            fn vec_db_value_should_return_reference_for_vec_db_value_only() {
                assert_accessor("vec<db_value>", &["vec<db_value>"], |v| {
                    v.vec_db_value().map(|_| ())
                });
                assert_eq!(
                    nested(vec![DbValue::None, DbValue::I64(1)])
                        .vec_db_value()
                        .unwrap(),
                    &vec![DbValue::None, DbValue::I64(1)]
                );
                assert!(nested(vec![]).vec_db_value().unwrap().is_empty());
            }
        }

        mod vec_bool {
            use super::*;

            #[test]
            fn vec_bool_should_convert_bytes_and_vectors_only() {
                assert_accessor(
                    "vec<bool>",
                    &["bytes", "vec<i64>", "vec<u64>", "vec<f64>", "vec<string>"],
                    |v| v.vec_bool().map(|_| ()),
                );
            }

            #[test]
            fn vec_bool_should_be_true_for_non_zero_items() {
                let expected = vec![false, true, true];

                assert_eq!(
                    DbValue::Bytes(vec![0, 1, 255]).vec_bool().unwrap(),
                    expected
                );
                assert_eq!(ints(&[0, 1, -1]).vec_bool().unwrap(), expected);
                assert_eq!(uints(&[0, 1, u64::MAX]).vec_bool().unwrap(), expected);
                assert_eq!(floats(&[0.0, 0.1, -3.0]).vec_bool().unwrap(), expected);
                assert_eq!(strings(&["0", "true", "1"]).vec_bool().unwrap(), expected);
            }

            #[test]
            fn vec_bool_float_should_be_false_for_both_zeros() {
                assert_eq!(
                    floats(&[0.0, -0.0, f64::NAN, f64::INFINITY])
                        .vec_bool()
                        .unwrap(),
                    vec![false, false, true, true]
                );
            }

            #[test]
            fn vec_bool_string_should_be_true_only_for_true_and_one() {
                assert_eq!(
                    strings(&["true", "1", "True", "", "false", "10"])
                        .vec_bool()
                        .unwrap(),
                    vec![true, true, false, false, false, false]
                );
            }

            #[test]
            fn vec_bool_should_return_empty_for_empty_input() {
                assert!(DbValue::Bytes(vec![]).vec_bool().unwrap().is_empty());
                assert!(ints(&[]).vec_bool().unwrap().is_empty());
                assert!(uints(&[]).vec_bool().unwrap().is_empty());
                assert!(floats(&[]).vec_bool().unwrap().is_empty());
                assert!(strings(&[]).vec_bool().unwrap().is_empty());
            }
        }

        mod type_name {
            use super::*;

            #[test]
            fn type_name_should_return_snake_case_variant_names() {
                for (name, sample) in SAMPLE_NAMES.iter().zip(samples()) {
                    assert_eq!(sample.type_name(), *name);
                }
            }
        }

        mod type_error {
            use super::*;

            #[test]
            fn type_error_should_be_type_error_with_message_and_caller_location() {
                let error = DbValue::type_error::<()>("a", "b").unwrap_err();

                assert_eq!(error.description, "Cannot convert 'a' to 'b'.");
                assert_eq!(error.ty, DbErrorType::TypeError);
                assert!(error.source_location.file().ends_with("db_value.rs"));
            }
        }

        mod amend_type_error {
            use super::*;

            #[test]
            fn amend_type_error_should_name_both_types() {
                let error =
                    DbValue::amend_type_error::<()>(&DbValue::None, &ints(&[])).unwrap_err();

                assert_eq!(error, amend_error("none", "vec<i64>"));
            }
        }

        mod vec_remove_first {
            use super::*;

            #[test]
            fn vec_remove_first_should_remove_one_occurrence_per_item() {
                assert_eq!(
                    DbValue::vec_remove_first(&[1, 2, 1, 3, 1], &[1, 1, 4]),
                    vec![2, 3, 1]
                );
            }

            #[test]
            fn vec_remove_first_should_keep_source_for_empty_or_missing() {
                assert_eq!(DbValue::vec_remove_first(&[1, 2], &[]), vec![1, 2]);
                assert_eq!(DbValue::vec_remove_first(&[1, 2], &[3]), vec![1, 2]);
                assert_eq!(
                    DbValue::vec_remove_first::<i64>(&[], &[3]),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn vec_remove_first_should_remove_all_when_matched() {
                assert_eq!(
                    DbValue::vec_remove_first(&[1, 2], &[2, 1]),
                    Vec::<i32>::new()
                );
            }
        }

        fn amend_sample(index: usize) -> DbValue {
            samples().remove(index)
        }

        fn add_supported(a: usize, b: usize) -> bool {
            matches!(
                (a, b),
                (0, 0)
                    | (1, 1)
                    | (2, 2)
                    | (3, 3)
                    | (3, 1)
                    | (3, 2)
                    | (4, 4)
                    | (5, 5)
                    | (6, 6)
                    | (7, 7)
                    | (8, 8)
                    | (5, 1)
                    | (6, 2)
                    | (7, 3)
                    | (8, 4)
                    | (9, _)
            )
        }

        mod amend_add {
            use super::*;

            #[allow(clippy::needless_range_loop)]
            #[test]
            fn amend_add_should_accept_exactly_the_supported_pairs() {
                for a in 0..11 {
                    for b in 0..11 {
                        let result = amend_sample(a).amend_add(&amend_sample(b));

                        if add_supported(a, b) {
                            assert!(result.is_ok(), "{a} {b}");
                        } else {
                            assert_eq!(
                                result,
                                Err(amend_error(SAMPLE_NAMES[a], SAMPLE_NAMES[b])),
                                "{a} {b}"
                            );
                        }
                    }
                }
            }

            #[test]
            fn amend_add_integers_should_saturate() {
                assert_eq!(
                    DbValue::I64(1).amend_add(&DbValue::I64(2)).unwrap(),
                    DbValue::I64(3)
                );
                assert_eq!(
                    DbValue::I64(i64::MAX).amend_add(&DbValue::I64(1)).unwrap(),
                    DbValue::I64(i64::MAX)
                );
                assert_eq!(
                    DbValue::I64(i64::MIN).amend_add(&DbValue::I64(-1)).unwrap(),
                    DbValue::I64(i64::MIN)
                );
                assert_eq!(
                    DbValue::U64(u64::MAX).amend_add(&DbValue::U64(1)).unwrap(),
                    DbValue::U64(u64::MAX)
                );
                assert_eq!(
                    DbValue::U64(1).amend_add(&DbValue::U64(2)).unwrap(),
                    DbValue::U64(3)
                );
            }

            #[test]
            fn amend_add_float_should_add_floats_and_integers() {
                let one = DbValue::from(1.5);

                assert_eq!(
                    one.amend_add(&DbValue::from(2.0)).unwrap(),
                    DbValue::from(3.5)
                );
                assert_eq!(
                    one.amend_add(&DbValue::I64(-2)).unwrap(),
                    DbValue::from(-0.5)
                );
                assert_eq!(one.amend_add(&DbValue::U64(2)).unwrap(), DbValue::from(3.5));
                assert!(
                    DbValue::from(f64::INFINITY)
                        .amend_add(&DbValue::from(f64::NEG_INFINITY))
                        .unwrap()
                        .to_f64()
                        .unwrap()
                        .to_f64()
                        .is_nan()
                );
                assert_eq!(
                    one.amend_add(&DbValue::U64(u64::MAX)).unwrap(),
                    DbValue::from(1.5 + u64::MAX as f64)
                );
            }

            #[test]
            fn amend_add_should_concatenate_strings_and_bytes() {
                assert_eq!(
                    DbValue::from("ab").amend_add(&DbValue::from("cd")).unwrap(),
                    DbValue::from("abcd")
                );
                assert_eq!(
                    DbValue::from("").amend_add(&DbValue::from("")).unwrap(),
                    DbValue::from("")
                );
                assert_eq!(
                    DbValue::Bytes(vec![1])
                        .amend_add(&DbValue::Bytes(vec![2, 3]))
                        .unwrap(),
                    DbValue::Bytes(vec![1, 2, 3])
                );
            }

            #[test]
            fn amend_add_should_extend_vectors() {
                assert_eq!(
                    ints(&[1]).amend_add(&ints(&[2, 3])).unwrap(),
                    ints(&[1, 2, 3])
                );
                assert_eq!(uints(&[1]).amend_add(&uints(&[2])).unwrap(), uints(&[1, 2]));
                assert_eq!(
                    floats(&[1.0]).amend_add(&floats(&[2.0])).unwrap(),
                    floats(&[1.0, 2.0])
                );
                assert_eq!(
                    strings(&["a"]).amend_add(&strings(&["b"])).unwrap(),
                    strings(&["a", "b"])
                );
                assert_eq!(ints(&[]).amend_add(&ints(&[])).unwrap(), ints(&[]));
            }

            #[test]
            fn amend_add_should_push_scalar_to_vectors() {
                assert_eq!(
                    ints(&[1]).amend_add(&DbValue::I64(2)).unwrap(),
                    ints(&[1, 2])
                );
                assert_eq!(
                    uints(&[1]).amend_add(&DbValue::U64(2)).unwrap(),
                    uints(&[1, 2])
                );
                assert_eq!(
                    floats(&[1.0]).amend_add(&DbValue::from(2.0)).unwrap(),
                    floats(&[1.0, 2.0])
                );
                assert_eq!(
                    strings(&["a"]).amend_add(&DbValue::from("b")).unwrap(),
                    strings(&["a", "b"])
                );
            }

            #[test]
            fn amend_add_should_extend_or_push_to_vec_db_value() {
                let base = nested(vec![DbValue::I64(1)]);

                assert_eq!(
                    base.amend_add(&nested(vec![DbValue::None, DbValue::from("a")]))
                        .unwrap(),
                    nested(vec![DbValue::I64(1), DbValue::None, DbValue::from("a")])
                );
                assert_eq!(
                    base.amend_add(&DbValue::None).unwrap(),
                    nested(vec![DbValue::I64(1), DbValue::None])
                );
                assert_eq!(
                    base.amend_add(&ints(&[5])).unwrap(),
                    nested(vec![DbValue::I64(1), ints(&[5])])
                );
            }

            #[test]
            fn amend_add_should_not_modify_operands() {
                let left = ints(&[1]);
                let right = ints(&[2]);

                let _ = left.amend_add(&right).unwrap();

                assert_eq!(left, ints(&[1]));
                assert_eq!(right, ints(&[2]));
            }
        }

        mod amend_remove {
            use super::*;

            #[allow(clippy::needless_range_loop)]
            #[test]
            fn amend_remove_should_accept_exactly_the_supported_pairs() {
                for a in 0..11 {
                    for b in 0..11 {
                        let result = amend_sample(a).amend_remove(&amend_sample(b));

                        if (a, b) == (0, 0) {
                            assert_eq!(
                                result,
                                Err(DbError::db(
                                    DbErrorType::TypeError,
                                    "Amend remove is not supported for bytes.".to_string()
                                ))
                            );
                        } else if add_supported(a, b) {
                            assert!(result.is_ok(), "{a} {b}");
                        } else {
                            assert_eq!(
                                result,
                                Err(amend_error(SAMPLE_NAMES[a], SAMPLE_NAMES[b])),
                                "{a} {b}"
                            );
                        }
                    }
                }
            }

            #[test]
            fn amend_remove_integers_should_saturate() {
                assert_eq!(
                    DbValue::I64(3).amend_remove(&DbValue::I64(2)).unwrap(),
                    DbValue::I64(1)
                );
                assert_eq!(
                    DbValue::I64(i64::MIN)
                        .amend_remove(&DbValue::I64(1))
                        .unwrap(),
                    DbValue::I64(i64::MIN)
                );
                assert_eq!(
                    DbValue::I64(i64::MAX)
                        .amend_remove(&DbValue::I64(-1))
                        .unwrap(),
                    DbValue::I64(i64::MAX)
                );
                assert_eq!(
                    DbValue::U64(1).amend_remove(&DbValue::U64(2)).unwrap(),
                    DbValue::U64(0)
                );
                assert_eq!(
                    DbValue::U64(5).amend_remove(&DbValue::U64(2)).unwrap(),
                    DbValue::U64(3)
                );
            }

            #[test]
            fn amend_remove_float_should_subtract_floats_and_integers() {
                let one = DbValue::from(1.5);

                assert_eq!(
                    one.amend_remove(&DbValue::from(2.0)).unwrap(),
                    DbValue::from(-0.5)
                );
                assert_eq!(
                    one.amend_remove(&DbValue::I64(-2)).unwrap(),
                    DbValue::from(3.5)
                );
                assert_eq!(
                    one.amend_remove(&DbValue::U64(1)).unwrap(),
                    DbValue::from(0.5)
                );
            }

            #[test]
            fn amend_remove_string_should_remove_all_occurrences() {
                assert_eq!(
                    DbValue::from("abcabc")
                        .amend_remove(&DbValue::from("b"))
                        .unwrap(),
                    DbValue::from("acac")
                );
                assert_eq!(
                    DbValue::from("aaa")
                        .amend_remove(&DbValue::from("aa"))
                        .unwrap(),
                    DbValue::from("a")
                );
                assert_eq!(
                    DbValue::from("abc")
                        .amend_remove(&DbValue::from("x"))
                        .unwrap(),
                    DbValue::from("abc")
                );
            }

            #[test]
            fn amend_remove_string_should_not_loop_on_empty_pattern() {
                assert_eq!(
                    DbValue::from("abc")
                        .amend_remove(&DbValue::from(""))
                        .unwrap(),
                    DbValue::from("abc")
                );
            }

            #[test]
            fn amend_remove_should_drop_first_match_per_item_in_vectors() {
                assert_eq!(
                    ints(&[1, 2, 1]).amend_remove(&ints(&[1])).unwrap(),
                    ints(&[2, 1])
                );
                assert_eq!(
                    uints(&[1, 2, 1]).amend_remove(&uints(&[1, 1, 1])).unwrap(),
                    uints(&[2])
                );
                assert_eq!(
                    floats(&[1.0, 2.0]).amend_remove(&floats(&[2.0])).unwrap(),
                    floats(&[1.0])
                );
                assert_eq!(
                    strings(&["a", "b", "a"])
                        .amend_remove(&strings(&["a", "c"]))
                        .unwrap(),
                    strings(&["b", "a"])
                );
            }

            #[test]
            fn amend_remove_should_drop_scalar_from_vectors() {
                assert_eq!(
                    ints(&[1, 2, 1]).amend_remove(&DbValue::I64(1)).unwrap(),
                    ints(&[2, 1])
                );
                assert_eq!(
                    uints(&[1, 2]).amend_remove(&DbValue::U64(9)).unwrap(),
                    uints(&[1, 2])
                );
                assert_eq!(
                    floats(&[0.0, -0.0])
                        .amend_remove(&DbValue::from(-0.0))
                        .unwrap(),
                    floats(&[0.0])
                );
                assert_eq!(
                    floats(&[f64::NAN])
                        .amend_remove(&DbValue::from(f64::NAN))
                        .unwrap(),
                    floats(&[])
                );
                assert_eq!(
                    strings(&["a", "b"])
                        .amend_remove(&DbValue::from("a"))
                        .unwrap(),
                    strings(&["b"])
                );
            }

            #[test]
            fn amend_remove_should_drop_items_from_vec_db_value() {
                let base = nested(vec![DbValue::I64(1), DbValue::None, DbValue::I64(1)]);

                assert_eq!(
                    base.amend_remove(&DbValue::I64(1)).unwrap(),
                    nested(vec![DbValue::None, DbValue::I64(1)])
                );
                assert_eq!(
                    base.amend_remove(&nested(vec![DbValue::None, DbValue::I64(1)]))
                        .unwrap(),
                    nested(vec![DbValue::I64(1)])
                );
                assert_eq!(base.amend_remove(&DbValue::from("missing")).unwrap(), base);
            }
        }

        mod amend_bitwise {
            use super::*;

            fn bitwise_supported(a: usize, b: usize) -> bool {
                matches!((a, b), (0, 0) | (1, 1) | (1, 2) | (2, 1) | (2, 2))
            }

            #[test]
            fn amend_bitwise_should_fall_back_for_unsupported_pairs() {
                for op in [BitwiseOp::And, BitwiseOp::Or, BitwiseOp::Xor] {
                    for a in 0..11 {
                        for b in 0..11 {
                            if bitwise_supported(a, b) {
                                continue;
                            }

                            let left = amend_sample(a);
                            let right = amend_sample(b);

                            assert_eq!(
                                left.amend_bitwise(&right, &op, true),
                                left.amend_add(&right),
                                "{a} {b}"
                            );
                            assert_eq!(
                                left.amend_bitwise(&right, &op, false),
                                left.amend_remove(&right),
                                "{a} {b}"
                            );
                        }
                    }
                }
            }

            #[test]
            fn amend_bitwise_should_ignore_fallback_flag_for_supported_pairs() {
                for op in [BitwiseOp::And, BitwiseOp::Or, BitwiseOp::Xor] {
                    for a in 0..3 {
                        for b in 0..3 {
                            if !bitwise_supported(a, b) {
                                continue;
                            }

                            let left = amend_sample(a);
                            let right = amend_sample(b);

                            assert_eq!(
                                left.amend_bitwise(&right, &op, true),
                                left.amend_bitwise(&right, &op, false)
                            );
                        }
                    }
                }
            }

            #[test]
            fn amend_bitwise_i64_should_apply_operator() {
                let a = DbValue::I64(0b1100);
                let b = DbValue::I64(0b1010);

                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::And, true).unwrap(),
                    DbValue::I64(0b1000)
                );
                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::Or, true).unwrap(),
                    DbValue::I64(0b1110)
                );
                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::Xor, true).unwrap(),
                    DbValue::I64(0b0110)
                );
            }

            #[test]
            fn amend_bitwise_u64_should_apply_operator() {
                let a = DbValue::U64(u64::MAX);
                let b = DbValue::U64(0xF0);

                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::And, true).unwrap(),
                    DbValue::U64(0xF0)
                );
                assert_eq!(
                    b.amend_bitwise(&a, &BitwiseOp::Or, true).unwrap(),
                    DbValue::U64(u64::MAX)
                );
                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::Xor, true).unwrap(),
                    DbValue::U64(u64::MAX ^ 0xF0)
                );
            }

            #[test]
            fn amend_bitwise_mixed_integers_should_keep_left_type_and_reinterpret_right() {
                assert_eq!(
                    DbValue::I64(-1)
                        .amend_bitwise(&DbValue::U64(u64::MAX), &BitwiseOp::And, true)
                        .unwrap(),
                    DbValue::I64(-1)
                );
                assert_eq!(
                    DbValue::U64(u64::MAX)
                        .amend_bitwise(&DbValue::I64(-1), &BitwiseOp::And, true)
                        .unwrap(),
                    DbValue::U64(u64::MAX)
                );
                assert_eq!(
                    DbValue::U64(0)
                        .amend_bitwise(&DbValue::I64(-1), &BitwiseOp::Or, false)
                        .unwrap(),
                    DbValue::U64(u64::MAX)
                );
                assert_eq!(
                    DbValue::I64(0)
                        .amend_bitwise(&DbValue::U64(u64::MAX), &BitwiseOp::Xor, false)
                        .unwrap(),
                    DbValue::I64(-1)
                );
            }

            #[test]
            fn amend_bitwise_bytes_should_pad_shorter_operand_with_zeros() {
                let a = DbValue::Bytes(vec![0b1100, 0xFF]);
                let b = DbValue::Bytes(vec![0b1010]);

                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::And, true).unwrap(),
                    DbValue::Bytes(vec![0b1000, 0])
                );
                assert_eq!(
                    a.amend_bitwise(&b, &BitwiseOp::Or, true).unwrap(),
                    DbValue::Bytes(vec![0b1110, 0xFF])
                );
                assert_eq!(
                    b.amend_bitwise(&a, &BitwiseOp::Xor, true).unwrap(),
                    DbValue::Bytes(vec![0b0110, 0xFF])
                );
            }

            #[test]
            fn amend_bitwise_bytes_should_handle_empty_operands() {
                let empty = DbValue::Bytes(vec![]);
                let one = DbValue::Bytes(vec![7]);

                assert_eq!(
                    empty.amend_bitwise(&empty, &BitwiseOp::Or, true).unwrap(),
                    empty
                );
                assert_eq!(
                    empty.amend_bitwise(&one, &BitwiseOp::Or, true).unwrap(),
                    one
                );
                assert_eq!(
                    one.amend_bitwise(&empty, &BitwiseOp::And, true).unwrap(),
                    DbValue::Bytes(vec![0])
                );
            }
        }

        mod bitwise_i64 {
            use super::*;

            #[test]
            fn bitwise_i64_should_apply_each_operator() {
                assert_eq!(DbValue::bitwise_i64(6, 3, &BitwiseOp::And), 2);
                assert_eq!(DbValue::bitwise_i64(6, 3, &BitwiseOp::Or), 7);
                assert_eq!(DbValue::bitwise_i64(6, 3, &BitwiseOp::Xor), 5);
            }
        }

        mod bitwise_u64 {
            use super::*;

            #[test]
            fn bitwise_u64_should_apply_each_operator() {
                assert_eq!(DbValue::bitwise_u64(6, 3, &BitwiseOp::And), 2);
                assert_eq!(DbValue::bitwise_u64(6, 3, &BitwiseOp::Or), 7);
                assert_eq!(DbValue::bitwise_u64(6, 3, &BitwiseOp::Xor), 5);
            }
        }

        mod bitwise_bytes {
            use super::*;

            #[test]
            fn bitwise_bytes_should_apply_each_operator_over_longest_operand() {
                assert_eq!(
                    DbValue::bitwise_bytes(&[6], &[3, 1], &BitwiseOp::And),
                    vec![2, 0]
                );
                assert_eq!(
                    DbValue::bitwise_bytes(&[6, 1], &[3], &BitwiseOp::Or),
                    vec![7, 1]
                );
                assert_eq!(
                    DbValue::bitwise_bytes(&[], &[], &BitwiseOp::Xor),
                    Vec::<u8>::new()
                );
                assert_eq!(DbValue::bitwise_bytes(&[6], &[3], &BitwiseOp::Xor), vec![5]);
            }
        }

        mod default {
            use super::*;

            #[allow(clippy::module_inception)]
            mod default {
                use super::*;

                #[test]
                fn default_should_be_zero_i64() {
                    assert_eq!(DbValue::default(), DbValue::I64(0));
                }
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_numbers_should_pick_widest_variant() {
                    assert_eq!(DbValue::from(-1_i32), DbValue::I64(-1));
                    assert_eq!(DbValue::from(i32::MIN), DbValue::I64(i64::from(i32::MIN)));
                    assert_eq!(DbValue::from(i64::MIN), DbValue::I64(i64::MIN));
                    assert_eq!(DbValue::from(u32::MAX), DbValue::U64(u64::from(u32::MAX)));
                    assert_eq!(DbValue::from(u64::MAX), DbValue::U64(u64::MAX));
                    assert_eq!(DbValue::from(usize::MAX), DbValue::U64(usize::MAX as u64));
                    assert_eq!(DbValue::from(1.5_f32), DbValue::F64(1.5.into()));
                    assert_eq!(DbValue::from(1.5_f64), DbValue::F64(1.5.into()));
                    assert_eq!(DbValue::from(DbF64::from(2.5)), DbValue::F64(2.5.into()));
                }

                #[test]
                fn from_f32_should_widen_exactly() {
                    assert_eq!(
                        DbValue::from(0.1_f32),
                        DbValue::F64(DbF64::from(f64::from(0.1_f32)))
                    );
                    assert!(DbValue::from(f32::NAN).to_f64().unwrap().to_f64().is_nan());
                }

                #[test]
                fn from_bool_should_be_u64_zero_or_one() {
                    assert_eq!(DbValue::from(true), DbValue::U64(1));
                    assert_eq!(DbValue::from(false), DbValue::U64(0));
                }

                #[test]
                fn from_strings_should_copy_text() {
                    let owned = "x".to_string();

                    assert_eq!(DbValue::from("x"), DbValue::String("x".to_string()));
                    assert_eq!(DbValue::from(&owned), DbValue::String("x".to_string()));
                    assert_eq!(DbValue::from(owned), DbValue::String("x".to_string()));
                    assert_eq!(DbValue::from(""), DbValue::String(String::new()));
                }

                #[test]
                #[cfg(unix)]
                fn from_path_should_replace_invalid_utf8_with_replacement_character() {
                    use std::ffi::OsString;
                    use std::os::unix::ffi::OsStringExt;

                    let path = PathBuf::from(OsString::from_vec(
                        "/a".bytes().chain([0xFF]).chain("b".bytes()).collect(),
                    ));

                    assert_eq!(DbValue::from(&path), DbValue::from("/a\u{FFFD}b"));
                    assert_eq!(DbValue::from(path), DbValue::from("/a\u{FFFD}b"));
                }

                #[test]
                fn from_path_should_use_lossy_string() {
                    let path = PathBuf::from("/some/path");

                    assert_eq!(DbValue::from(&path), DbValue::from("/some/path"));
                    assert_eq!(DbValue::from(path), DbValue::from("/some/path"));
                }

                #[test]
                fn from_system_time_should_store_serialized_bytes() {
                    let time = SystemTime::UNIX_EPOCH + Duration::new(5, 6_000);

                    assert_eq!(
                        DbValue::from(time),
                        DbValue::Bytes(<SystemTime as AgdbSerialize>::serialize(&time))
                    );
                }

                #[test]
                fn from_addresses_should_store_display_string() {
                    let socket: SocketAddr = "127.0.0.1:80".parse().unwrap();
                    let v6: SocketAddr = "[::1]:80".parse().unwrap();
                    let ip: IpAddr = "::1".parse().unwrap();

                    assert_eq!(DbValue::from(socket), DbValue::from("127.0.0.1:80"));
                    assert_eq!(DbValue::from(v6), DbValue::from("[::1]:80"));
                    assert_eq!(DbValue::from(ip), DbValue::from("::1"));
                }

                #[test]
                fn from_query_id_should_use_numeric_id_or_alias_string() {
                    assert_eq!(
                        DbValue::from(QueryId::Id(crate::DbId(-3))),
                        DbValue::I64(-3)
                    );
                    assert_eq!(DbValue::from(QueryId::from("a")), DbValue::from("a"));
                }

                #[test]
                fn from_vec_should_pick_vector_variant() {
                    assert_eq!(DbValue::from(vec![1_u8, 2]), DbValue::Bytes(vec![1, 2]));
                    assert_eq!(DbValue::from(vec![1_i64]), ints(&[1]));
                    assert_eq!(DbValue::from(vec![-1_i32]), ints(&[-1]));
                    assert_eq!(DbValue::from(vec![1_u64]), uints(&[1]));
                    assert_eq!(DbValue::from(vec![1_u32]), uints(&[1]));
                    assert_eq!(DbValue::from(vec![1_usize]), uints(&[1]));
                    assert_eq!(DbValue::from(vec![1.5_f64]), floats(&[1.5]));
                    assert_eq!(DbValue::from(vec![1.5_f32]), floats(&[1.5]));
                    assert_eq!(DbValue::from(vec![DbF64::from(1.5)]), floats(&[1.5]));
                    assert_eq!(DbValue::from(vec!["a".to_string()]), strings(&["a"]));
                    assert_eq!(DbValue::from(vec!["a"]), strings(&["a"]));
                    assert_eq!(DbValue::from(vec![true, false]), uints(&[1, 0]));
                }

                #[test]
                fn from_vec_empty_should_keep_declared_type() {
                    assert_eq!(DbValue::from(Vec::<u8>::new()), DbValue::Bytes(vec![]));
                    assert_eq!(DbValue::from(Vec::<i64>::new()), ints(&[]));
                    assert_eq!(DbValue::from(Vec::<String>::new()), strings(&[]));
                    assert_eq!(DbValue::from(Vec::<PathBuf>::new()), nested(vec![]));
                }

                #[test]
                fn from_slice_should_copy_into_same_variants_as_vec() {
                    assert_eq!(DbValue::from(&[1_u8][..]), DbValue::Bytes(vec![1]));
                    assert_eq!(DbValue::from(&[1_i64][..]), ints(&[1]));
                    assert_eq!(DbValue::from(&[1_i32][..]), ints(&[1]));
                    assert_eq!(DbValue::from(&[1_u64][..]), uints(&[1]));
                    assert_eq!(DbValue::from(&[1_u32][..]), uints(&[1]));
                    assert_eq!(DbValue::from(&[1_usize][..]), uints(&[1]));
                    assert_eq!(DbValue::from(&[1.5_f64][..]), floats(&[1.5]));
                    assert_eq!(DbValue::from(&[1.5_f32][..]), floats(&[1.5]));
                    assert_eq!(DbValue::from(&[DbF64::from(1.5)][..]), floats(&[1.5]));
                    assert_eq!(DbValue::from(&["a".to_string()][..]), strings(&["a"]));
                    assert_eq!(DbValue::from(&["a"][..]), strings(&["a"]));
                    assert_eq!(DbValue::from(&[true, false][..]), uints(&[1, 0]));
                    assert_eq!(DbValue::from(&[PathBuf::from("p")][..]), strings(&["p"]));
                }

                #[test]
                fn from_array_should_copy_into_same_variants_as_vec() {
                    assert_eq!(DbValue::from([1_u8, 2]), DbValue::Bytes(vec![1, 2]));
                    assert_eq!(DbValue::from([1_i32]), ints(&[1]));
                    assert_eq!(DbValue::from([1_i64]), ints(&[1]));
                    assert_eq!(DbValue::from([1_u64]), uints(&[1]));
                    assert_eq!(DbValue::from([1_u32]), uints(&[1]));
                    assert_eq!(DbValue::from([1_usize]), uints(&[1]));
                    assert_eq!(DbValue::from([1.5_f32]), floats(&[1.5]));
                    assert_eq!(DbValue::from([1.5_f64]), floats(&[1.5]));
                    assert_eq!(DbValue::from([DbF64::from(1.5)]), floats(&[1.5]));
                    assert_eq!(DbValue::from(["a".to_string()]), strings(&["a"]));
                    assert_eq!(DbValue::from(["a"]), strings(&["a"]));
                    assert_eq!(DbValue::from([true]), uints(&[1]));
                    assert_eq!(DbValue::from([0_u8; 0]), DbValue::Bytes(vec![]));
                }

                #[test]
                fn from_vec_of_marker_types_should_use_their_conversion() {
                    assert_eq!(
                        DbValue::from(vec![TestEnumString::A, TestEnumString::B]),
                        strings(&["A", "B"])
                    );
                    assert_eq!(
                        DbValue::from(vec![PathBuf::from("a"), PathBuf::from("b")]),
                        strings(&["a", "b"])
                    );
                    assert_eq!(
                        DbValue::from(vec!["127.0.0.1".parse::<IpAddr>().unwrap()]),
                        strings(&["127.0.0.1"])
                    );
                    assert_eq!(
                        DbValue::from(vec!["127.0.0.1:1".parse::<SocketAddr>().unwrap()]),
                        strings(&["127.0.0.1:1"])
                    );
                }

                #[test]
                fn from_vec_of_system_time_should_be_vec_db_value_of_bytes() {
                    let time = SystemTime::UNIX_EPOCH + Duration::new(1, 0);

                    assert_eq!(DbValue::from(vec![time]), nested(vec![DbValue::from(time)]));
                }

                #[test]
                fn from_vec_of_marker_types_should_pick_scalar_vector_when_uniform() {
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::I64(1), DbValue::I64(-2)])),
                        ints(&[1, -2])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::U64(1), DbValue::U64(2)])),
                        uints(&[1, 2])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::from(1.5), DbValue::from(2.5)])),
                        floats(&[1.5, 2.5])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::from("a"), DbValue::from("b")])),
                        strings(&["a", "b"])
                    );
                }

                #[test]
                fn from_vec_of_marker_types_should_keep_other_variants_as_vec_db_value() {
                    for sample in [
                        DbValue::Bytes(vec![1]),
                        ints(&[1]),
                        uints(&[1]),
                        floats(&[1.0]),
                        strings(&["a"]),
                        nested(vec![]),
                        DbValue::None,
                    ] {
                        assert_eq!(
                            DbValue::from(wrapped(vec![sample.clone(), sample.clone()])),
                            nested(vec![sample.clone(), sample])
                        );
                    }
                }

                #[test]
                fn from_vec_of_marker_types_should_not_panic_on_heterogeneous_values() {
                    for values in [
                        vec![DbValue::I64(1), DbValue::from("a")],
                        vec![DbValue::U64(1), DbValue::None],
                        vec![DbValue::from(1.5), DbValue::from("a")],
                        vec![DbValue::from("a"), DbValue::I64(1)],
                        vec![DbValue::I64(1), DbValue::Bytes(vec![])],
                        vec![DbValue::I64(i64::MAX), DbValue::I64(1), DbValue::None],
                    ] {
                        assert_eq!(
                            DbValue::from(wrapped(values.clone())),
                            nested(values.clone()),
                            "{values:?}"
                        );
                    }
                }

                #[test]
                fn from_vec_of_marker_types_should_coerce_to_the_type_of_the_first_value() {
                    let limit = 1_u64 << 53;

                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::I64(1), DbValue::U64(2)])),
                        ints(&[1, 2])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::U64(2), DbValue::I64(1)])),
                        DbValue::VecU64(vec![2, 1])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::from(1.5), DbValue::U64(limit)])),
                        DbValue::VecF64(vec![1.5.into(), (limit as f64).into()])
                    );
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::from(1.5), DbValue::U64(limit + 1)])),
                        nested(vec![DbValue::from(1.5), DbValue::U64(limit + 1)])
                    );
                }

                #[test]
                fn from_vec_of_marker_types_should_not_panic_on_out_of_range_numbers() {
                    assert_eq!(
                        DbValue::from(wrapped(vec![DbValue::U64(u64::MAX), DbValue::I64(-1)])),
                        nested(vec![DbValue::U64(u64::MAX), DbValue::I64(-1)])
                    );
                }

                #[test]
                fn from_slice_of_marker_types_should_clone_into_vec_conversion() {
                    let items = [TestEnumString::B, TestEnumString::A];

                    assert_eq!(DbValue::from(&items[..]), strings(&["B", "A"]));
                    assert_eq!(
                        DbValue::from(&wrapped(vec![DbValue::I64(1), DbValue::None])[..]),
                        nested(vec![DbValue::I64(1), DbValue::None])
                    );
                }
            }
        }

        mod display {
            use super::*;

            mod fmt {
                use super::*;

                #[test]
                fn fmt_should_print_scalars() {
                    assert_eq!(DbValue::Bytes("hi".as_bytes().to_vec()).to_string(), "hi");
                    assert_eq!(
                        DbValue::Bytes([0xFF].into_iter().chain("a".bytes()).collect()).to_string(),
                        "\u{FFFD}a"
                    );
                    assert_eq!(DbValue::Bytes(vec![]).to_string(), "");
                    assert_eq!(DbValue::I64(i64::MIN).to_string(), i64::MIN.to_string());
                    assert_eq!(DbValue::U64(u64::MAX).to_string(), u64::MAX.to_string());
                    assert_eq!(DbValue::from("a b").to_string(), "a b");
                    assert_eq!(DbValue::from("").to_string(), "");
                    assert_eq!(DbValue::None.to_string(), "");
                }

                #[test]
                fn fmt_float_should_use_shortest_rust_representation() {
                    assert_eq!(DbValue::from(1.5).to_string(), "1.5");
                    assert_eq!(DbValue::from(1.0).to_string(), "1");
                    assert_eq!(DbValue::from(-0.0).to_string(), "-0");
                    assert_eq!(DbValue::from(f64::NAN).to_string(), "NaN");
                    assert_eq!(DbValue::from(f64::INFINITY).to_string(), "inf");
                    assert_eq!(DbValue::from(f64::NEG_INFINITY).to_string(), "-inf");
                }

                #[test]
                fn fmt_vectors_should_join_items_in_brackets() {
                    assert_eq!(ints(&[1, -2]).to_string(), "[1, -2]");
                    assert_eq!(uints(&[1, 2]).to_string(), "[1, 2]");
                    assert_eq!(floats(&[1.5, 2.0]).to_string(), "[1.5, 2]");
                    assert_eq!(strings(&["a", "b"]).to_string(), "[a, b]");
                    assert_eq!(strings(&["a"]).to_string(), "[a]");
                }

                #[test]
                fn fmt_empty_vectors_should_print_empty_brackets() {
                    assert_eq!(ints(&[]).to_string(), "[]");
                    assert_eq!(uints(&[]).to_string(), "[]");
                    assert_eq!(floats(&[]).to_string(), "[]");
                    assert_eq!(strings(&[]).to_string(), "[]");
                    assert_eq!(nested(vec![]).to_string(), "[]");
                }

                #[test]
                fn fmt_vec_db_value_should_print_items_recursively() {
                    assert_eq!(
                        nested(vec![
                            DbValue::I64(1),
                            DbValue::None,
                            strings(&["a", "b"]),
                            nested(vec![DbValue::from("x")])
                        ])
                        .to_string(),
                        "[1, , [a, b], [x]]"
                    );
                }

                #[test]
                fn fmt_should_support_width_free_formatting_via_format_macro() {
                    assert_eq!(format!("<{}>", DbValue::I64(7)), "<7>");
                    assert_eq!(format!("<{}>", DbValue::None), "<>");
                }
            }
        }

        mod stable_hash {
            use super::*;

            #[allow(clippy::module_inception)]
            mod stable_hash {
                use super::*;

                #[test]
                fn stable_hash_should_delegate_to_the_payload() {
                    assert_eq!(
                        DbValue::Bytes(vec![1, 2]).stable_hash(),
                        vec![1_u8, 2].stable_hash()
                    );
                    assert_eq!(DbValue::I64(-5).stable_hash(), (-5_i64).stable_hash());
                    assert_eq!(DbValue::U64(5).stable_hash(), 5_u64.stable_hash());
                    assert_eq!(
                        DbValue::from(1.5).stable_hash(),
                        DbF64::from(1.5).stable_hash()
                    );
                    assert_eq!(
                        DbValue::from("ab").stable_hash(),
                        "ab".to_string().stable_hash()
                    );
                    assert_eq!(ints(&[1, 2]).stable_hash(), vec![1_i64, 2].stable_hash());
                    assert_eq!(uints(&[1, 2]).stable_hash(), vec![1_u64, 2].stable_hash());
                    assert_eq!(
                        floats(&[1.5]).stable_hash(),
                        vec![DbF64::from(1.5)].stable_hash()
                    );
                    assert_eq!(
                        strings(&["a"]).stable_hash(),
                        vec!["a".to_string()].stable_hash()
                    );
                    assert_eq!(
                        nested(vec![DbValue::I64(1)]).stable_hash(),
                        vec![DbValue::I64(1)].stable_hash()
                    );
                }

                #[test]
                fn stable_hash_none_should_be_u64_max() {
                    assert_eq!(DbValue::None.stable_hash(), u64::MAX);
                }

                #[test]
                fn stable_hash_should_be_pinned() {
                    assert_eq!(DbValue::from(1.0).stable_hash(), 0x3ff0_0000_0000_0000);
                    assert_eq!(floats(&[1.5]).stable_hash(), 0x30a5_3008_47b9_284c);
                    assert_eq!(strings(&["a", "bc"]).stable_hash(), 0xf0b8_9c03_e7b0_3a69);
                    assert_eq!(
                        DbValue::Bytes("a".as_bytes().to_vec()).stable_hash(),
                        0x7fb9_150e_5f1b_3601
                    );
                    assert_eq!(
                        nested(vec![
                            DbValue::I64(1),
                            DbValue::Bytes("a".as_bytes().to_vec()),
                            DbValue::None
                        ])
                        .stable_hash(),
                        0xfb5c_b2ce_619b_15da
                    );
                }

                #[test]
                fn stable_hash_should_be_deterministic_for_equal_values() {
                    for (left, right) in samples().into_iter().zip(samples()) {
                        assert_eq!(left.stable_hash(), right.stable_hash());
                    }
                }

                #[test]
                fn stable_hash_should_distinguish_float_zero_signs() {
                    assert_ne!(
                        DbValue::from(0.0).stable_hash(),
                        DbValue::from(-0.0).stable_hash()
                    );
                }
            }
        }
    }

    mod try_from {
        use super::*;

        #[allow(clippy::module_inception)]
        mod try_from {
            use super::*;

            #[test]
            fn try_from_should_round_trip_scalars() {
                assert_eq!(i64::try_from(DbValue::from(i64::MIN)).unwrap(), i64::MIN);
                assert_eq!(i32::try_from(DbValue::from(i32::MIN)).unwrap(), i32::MIN);
                assert_eq!(u64::try_from(DbValue::from(u64::MAX)).unwrap(), u64::MAX);
                assert_eq!(u32::try_from(DbValue::from(u32::MAX)).unwrap(), u32::MAX);
                assert_eq!(f64::try_from(DbValue::from(1.5)).unwrap(), 1.5);
                assert_eq!(f32::try_from(DbValue::from(1.5_f32)).unwrap(), 1.5_f32);
                assert_eq!(String::try_from(DbValue::from("a")).unwrap(), "a");
                assert!(bool::try_from(DbValue::from(true)).unwrap());
                assert!(!bool::try_from(DbValue::from(false)).unwrap());
                assert_eq!(
                    Vec::<u8>::try_from(DbValue::Bytes(vec![1, 2])).unwrap(),
                    vec![1, 2]
                );
            }

            #[test]
            fn try_from_integer_should_fail_when_out_of_range() {
                assert_eq!(
                    u32::try_from(DbValue::U64(u64::from(u32::MAX) + 1))
                        .unwrap_err()
                        .description,
                    u32::try_from(u64::from(u32::MAX) + 1)
                        .unwrap_err()
                        .to_string()
                );
                assert!(i32::try_from(DbValue::I64(i64::from(i32::MAX) + 1)).is_err());
                assert!(i32::try_from(DbValue::I64(i64::from(i32::MIN) - 1)).is_err());
                assert!(u64::try_from(DbValue::I64(-1)).is_err());
                assert!(u32::try_from(DbValue::I64(-1)).is_err());
                assert!(i64::try_from(DbValue::U64(u64::MAX)).is_err());
            }

            #[test]
            fn try_from_should_convert_between_integer_variants_when_in_range() {
                assert_eq!(u64::try_from(DbValue::I64(5)).unwrap(), 5);
                assert_eq!(i64::try_from(DbValue::U64(5)).unwrap(), 5);
                assert_eq!(u32::try_from(DbValue::I64(5)).unwrap(), 5);
                assert_eq!(i32::try_from(DbValue::U64(5)).unwrap(), 5);
                assert_eq!(f64::try_from(DbValue::I64(-5)).unwrap(), -5.0);
                assert_eq!(f32::try_from(DbValue::U64(5)).unwrap(), 5.0);
            }

            #[test]
            fn try_from_f32_should_narrow_with_rounding() {
                assert_eq!(f32::try_from(DbValue::from(1e300)).unwrap(), f32::INFINITY);
                assert!(f32::try_from(DbValue::from(f64::NAN)).unwrap().is_nan());
            }

            #[test]
            fn try_from_should_fail_for_wrong_variant() {
                assert_eq!(
                    String::try_from(DbValue::I64(1)).unwrap_err(),
                    type_error("i64", "string")
                );
                assert_eq!(
                    Vec::<u8>::try_from(DbValue::from("a")).unwrap_err(),
                    type_error("string", "bytes")
                );
                assert_eq!(
                    u64::try_from(DbValue::from("a")).unwrap_err(),
                    type_error("string", "u64")
                );
                assert_eq!(
                    i64::try_from(DbValue::from(1.5)).unwrap_err(),
                    type_error("f64", "i64")
                );
                assert_eq!(
                    f64::try_from(DbValue::from("a")).unwrap_err(),
                    type_error("string", "f64")
                );
                assert_eq!(
                    bool::try_from(DbValue::Bytes(vec![])).unwrap_err(),
                    type_error("bytes", "bool")
                );
                assert!(u32::try_from(DbValue::None).is_err());
                assert!(i32::try_from(DbValue::None).is_err());
                assert!(f32::try_from(DbValue::None).is_err());
            }

            #[test]
            fn try_from_path_should_convert_string() {
                assert_eq!(
                    PathBuf::try_from(DbValue::from("/a/b")).unwrap(),
                    PathBuf::from("/a/b")
                );
                assert_eq!(
                    PathBuf::try_from(DbValue::from("")).unwrap(),
                    PathBuf::new()
                );
                assert!(PathBuf::try_from(DbValue::I64(1)).is_err());
            }

            #[test]
            fn try_from_system_time_should_round_trip_bytes() {
                let time = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_000);

                assert_eq!(SystemTime::try_from(DbValue::from(time)).unwrap(), time);
            }

            #[test]
            fn try_from_system_time_should_fail_for_wrong_variant_or_bad_bytes() {
                assert!(SystemTime::try_from(DbValue::from("a")).is_err());
                assert!(SystemTime::try_from(DbValue::Bytes(vec![])).is_err());
                assert!(SystemTime::try_from(DbValue::Bytes(vec![1])).is_err());
                assert!(SystemTime::try_from(DbValue::Bytes(vec![0xFF; 40])).is_err());
            }

            #[test]
            fn try_from_socket_addr_should_parse_string() {
                assert_eq!(
                    SocketAddr::try_from(DbValue::from("127.0.0.1:80")).unwrap(),
                    "127.0.0.1:80".parse::<SocketAddr>().unwrap()
                );
                assert_eq!(
                    SocketAddr::try_from(DbValue::from("[::1]:1")).unwrap(),
                    "[::1]:1".parse::<SocketAddr>().unwrap()
                );
            }

            #[test]
            fn try_from_socket_addr_should_fail_for_invalid_text_or_variant() {
                let error = SocketAddr::try_from(DbValue::from("nope")).unwrap_err();

                assert_eq!(
                    error.description,
                    format!(
                        "Cannot convert string to SocketAddr: {}",
                        "nope".parse::<SocketAddr>().unwrap_err()
                    )
                );
                assert_eq!(error.ty, DbErrorType::TypeError);
                assert!(SocketAddr::try_from(DbValue::from("127.0.0.1")).is_err());
                assert!(SocketAddr::try_from(DbValue::I64(1)).is_err());
            }

            #[test]
            fn try_from_ip_addr_should_parse_string() {
                assert_eq!(
                    IpAddr::try_from(DbValue::from("10.0.0.1")).unwrap(),
                    "10.0.0.1".parse::<IpAddr>().unwrap()
                );
                assert_eq!(
                    IpAddr::try_from(DbValue::from("::")).unwrap(),
                    "::".parse::<IpAddr>().unwrap()
                );
            }

            #[test]
            fn try_from_ip_addr_should_fail_for_invalid_text_or_variant() {
                let error = IpAddr::try_from(DbValue::from("300.0.0.1")).unwrap_err();

                assert_eq!(
                    error.description,
                    format!(
                        "Cannot convert string to IpAddr: {}",
                        "300.0.0.1".parse::<IpAddr>().unwrap_err()
                    )
                );
                assert!(IpAddr::try_from(DbValue::from("")).is_err());
                assert!(IpAddr::try_from(DbValue::None).is_err());
            }

            #[test]
            fn try_from_vec_should_convert_every_vector_variant() {
                assert_eq!(Vec::<i64>::try_from(ints(&[1, -2])).unwrap(), vec![1, -2]);
                assert_eq!(Vec::<u64>::try_from(uints(&[1, 2])).unwrap(), vec![1, 2]);
                assert_eq!(Vec::<f64>::try_from(floats(&[1.5])).unwrap(), vec![1.5]);
                assert_eq!(
                    Vec::<String>::try_from(strings(&["a", "b"])).unwrap(),
                    vec!["a".to_string(), "b".to_string()]
                );
                assert_eq!(
                    Vec::<i64>::try_from(nested(vec![DbValue::I64(1), DbValue::U64(2)])).unwrap(),
                    vec![1, 2]
                );
            }

            #[test]
            fn try_from_vec_should_convert_items_between_numeric_variants() {
                assert_eq!(Vec::<u64>::try_from(ints(&[1, 2])).unwrap(), vec![1, 2]);
                assert_eq!(Vec::<i64>::try_from(uints(&[1, 2])).unwrap(), vec![1, 2]);
                assert!(Vec::<u64>::try_from(ints(&[1, -2])).is_err());
                assert!(Vec::<i32>::try_from(ints(&[i64::MAX])).is_err());
            }

            #[test]
            fn try_from_vec_should_fail_when_an_item_fails() {
                assert!(Vec::<String>::try_from(ints(&[1])).is_err());
                assert!(Vec::<i64>::try_from(strings(&["a"])).is_err());
                assert!(
                    Vec::<i64>::try_from(nested(vec![DbValue::I64(1), DbValue::None])).is_err()
                );
            }

            #[test]
            fn try_from_vec_should_accept_empty_vectors_and_bytes() {
                assert_eq!(Vec::<i64>::try_from(ints(&[])).unwrap(), Vec::<i64>::new());
                assert_eq!(
                    Vec::<i64>::try_from(nested(vec![])).unwrap(),
                    Vec::<i64>::new()
                );
                assert_eq!(
                    Vec::<i64>::try_from(DbValue::Bytes(vec![])).unwrap(),
                    Vec::<i64>::new()
                );
            }

            #[test]
            fn try_from_vec_should_deserialize_bytes_of_db_values() {
                let bytes = AgdbSerialize::serialize(&vec![DbValue::I64(1), DbValue::U64(2)]);

                assert_eq!(
                    Vec::<i64>::try_from(DbValue::Bytes(bytes.clone())).unwrap(),
                    vec![1, 2]
                );
            }

            #[test]
            fn try_from_vec_should_describe_corrupt_bytes() {
                let error = Vec::<i64>::try_from(DbValue::Bytes(vec![1])).unwrap_err();

                assert!(
                    error
                        .description
                        .starts_with("Cannot convert 'bytes' to 'vec<db_value>': "),
                    "{}",
                    error.description
                );
            }

            #[test]
            fn try_from_vec_i64_should_reach_every_source_variant() {
                let bytes = AgdbSerialize::serialize(&vec![DbValue::I64(1)]);

                assert_eq!(Vec::<i64>::try_from(ints(&[1])).unwrap(), vec![1]);
                assert_eq!(Vec::<i64>::try_from(uints(&[1])).unwrap(), vec![1]);
                assert!(Vec::<i64>::try_from(floats(&[1.5])).is_err());
                assert!(Vec::<i64>::try_from(strings(&["a"])).is_err());
                assert_eq!(
                    Vec::<i64>::try_from(nested(vec![DbValue::I64(1)])).unwrap(),
                    vec![1]
                );
                assert!(
                    Vec::<i64>::try_from(DbValue::Bytes(vec![]))
                        .unwrap()
                        .is_empty()
                );
                assert_eq!(
                    Vec::<i64>::try_from(DbValue::Bytes(bytes)).unwrap(),
                    vec![1]
                );
                assert!(Vec::<i64>::try_from(DbValue::Bytes(vec![1])).is_err());
                assert!(Vec::<i64>::try_from(DbValue::I64(1)).is_err());
                assert!(Vec::<i64>::try_from(DbValue::U64(1)).is_err());
                assert!(Vec::<i64>::try_from(DbValue::from(1.5)).is_err());
                assert!(Vec::<i64>::try_from(DbValue::from("a")).is_err());
                assert!(Vec::<i64>::try_from(DbValue::None).is_err());
            }

            #[test]
            fn try_from_vec_should_fail_for_scalars() {
                for (value, name) in [
                    (DbValue::I64(1), "i64"),
                    (DbValue::U64(1), "u64"),
                    (DbValue::from(1.5), "f64"),
                    (DbValue::from("a"), "string"),
                    (DbValue::None, "none"),
                ] {
                    assert_eq!(
                        Vec::<i64>::try_from(value).unwrap_err(),
                        type_error(name, "vec<db_value>")
                    );
                }
            }

            #[test]
            fn try_from_vec_should_round_trip_through_from() {
                let paths = vec![PathBuf::from("a"), PathBuf::from("b")];
                let addrs: Vec<SocketAddr> = vec!["127.0.0.1:1".parse().unwrap()];
                let times = vec![SystemTime::UNIX_EPOCH + Duration::new(3, 4_000)];
                let ips: Vec<IpAddr> = vec!["127.0.0.1".parse().unwrap(), "::".parse().unwrap()];

                assert_eq!(
                    Vec::<PathBuf>::try_from(DbValue::from(paths.clone())).unwrap(),
                    paths
                );
                assert_eq!(
                    Vec::<SocketAddr>::try_from(DbValue::from(addrs.clone())).unwrap(),
                    addrs
                );
                assert_eq!(
                    Vec::<SystemTime>::try_from(DbValue::from(times.clone())).unwrap(),
                    times
                );
                assert_eq!(
                    Vec::<IpAddr>::try_from(DbValue::from(ips.clone())).unwrap(),
                    ips
                );
            }

            #[test]
            fn try_from_vec_should_round_trip_user_types_with_mixed_conversion() {
                let items = vec![TestEnumString::A, TestEnumString::B];
                let value = DbValue::from(items);

                assert_eq!(
                    value.vec_string().unwrap(),
                    &vec!["A".to_string(), "B".to_string()]
                );
                assert_eq!(
                    Vec::<String>::try_from(value).unwrap(),
                    vec!["A".to_string(), "B".to_string()]
                );
            }
        }
    }

    mod db_values {
        use super::*;

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_db_values_should_wrap_each_item() {
                    assert_eq!(
                        DbValues::from(vec![1, 2]).0,
                        vec![DbValue::I64(1), DbValue::I64(2)]
                    );
                    assert_eq!(
                        DbValues::from(&vec!["a".to_string()]).0,
                        vec![DbValue::from("a")]
                    );
                    assert_eq!(
                        DbValues::from(&["a", "b"][..]).0,
                        vec![DbValue::from("a"), DbValue::from("b")]
                    );
                    assert_eq!(
                        DbValues::from([1.5, 2.5]).0,
                        vec![DbValue::from(1.5), DbValue::from(2.5)]
                    );
                    assert_eq!(DbValues::from(Vec::<i32>::new()).0, vec![]);
                    assert_eq!(DbValues::from([0_u64; 0]).0, vec![]);
                }

                #[test]
                fn from_db_values_scalar_should_wrap_single_value() {
                    assert_eq!(DbValues::from(1_u64).0, vec![DbValue::U64(1)]);
                    assert_eq!(DbValues::from(1_u32).0, vec![DbValue::U64(1)]);
                    assert_eq!(DbValues::from(1_usize).0, vec![DbValue::U64(1)]);
                    assert_eq!(DbValues::from(-1_i64).0, vec![DbValue::I64(-1)]);
                    assert_eq!(DbValues::from(-1_i32).0, vec![DbValue::I64(-1)]);
                    assert_eq!(DbValues::from(1.5_f64).0, vec![DbValue::from(1.5)]);
                    assert_eq!(DbValues::from(1.5_f32).0, vec![DbValue::from(1.5)]);
                    assert_eq!(DbValues::from(DbF64::from(1.5)).0, vec![DbValue::from(1.5)]);
                    assert_eq!(DbValues::from("a").0, vec![DbValue::from("a")]);
                    assert_eq!(DbValues::from(&"a".to_string()).0, vec![DbValue::from("a")]);
                    assert_eq!(DbValues::from("a".to_string()).0, vec![DbValue::from("a")]);
                }
            }
        }
    }
}
