use crate::DbValue;
use crate::QueryId;
use crate::graph_search::SearchControl;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::mem::discriminant;

/// Logical operator for query conditions
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum QueryConditionLogic {
    /// Logical AND (&&)
    And,

    /// Logical Or (||)
    Or,
}

/// Query condition modifier
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum QueryConditionModifier {
    /// No modifier
    None,

    /// Continues the search beyond the current element
    /// if the condition being modified passes. Only controls
    /// traversal, does not affect element selection.
    Beyond,

    /// Reversal of the result (equivalent to `!`).
    Not,

    /// Stops the search beyond the current element
    /// if the condition being modified passes. Only controls
    /// traversal, does not affect element selection.
    NotBeyond,
}

/// Query condition data
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum QueryConditionData {
    /// Distance from the search origin. Takes count comparison
    /// (e.g. Equal, GreaterThan).
    Distance(CountComparison),

    /// Is the current element an edge? I.e. `id < 0`.
    Edge,

    /// Tests number of edges (from+to) of the current element.
    /// Only nodes will pass. Self-referential edges are
    /// counted twice. Takes count comparison
    /// (e.g. Equal, GreaterThan).
    EdgeCount(CountComparison),

    /// Tests the number of outgoing edges (from) of the
    /// current element. Takes count comparison
    /// (e.g. Equal, GreaterThan).
    EdgeCountFrom(CountComparison),

    /// Tests the number of incoming edges (to) of the
    /// current element. Takes count comparison
    /// (e.g. Equal, GreaterThan).
    EdgeCountTo(CountComparison),

    /// Tests if the current id is in the list of ids.
    Ids(Vec<QueryId>),

    /// Tests if the current element has a property `key`
    /// with a value that evaluates true against `comparison`.
    KeyValue(KeyValueComparison),

    /// Test if the current element has **all** of the keys listed.
    Keys(Vec<DbValue>),

    /// Is the current element a node? I.e. `0 < id`.
    Node,

    /// Nested list of conditions (equivalent to brackets).
    Where(Vec<QueryCondition>),
}

/// Query condition. The condition consists of
/// `data`, logic operator and a modifier.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub struct QueryCondition {
    /// Logic operator (e.g. And, Or)
    pub logic: QueryConditionLogic,

    /// Condition modifier (e.g. None, Beyond, Not, NotBeyond)
    pub modifier: QueryConditionModifier,

    /// Condition data (or type) defining what type
    /// of validation is to be performed.
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    pub data: QueryConditionData,
}

impl QueryCondition {
    pub(crate) fn is_plain(&self) -> bool {
        matches!(
            self.modifier,
            QueryConditionModifier::None | QueryConditionModifier::Not
        ) && !matches!(
            self.data,
            QueryConditionData::Distance(_) | QueryConditionData::Where(_)
        )
    }
}

/// Comparison of unsigned integers (`u64`) used
/// by `distance()` and `edge_count*()` conditions. Supports
/// the usual set of named comparisons: `==, !=, <, <=, >, >=`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum CountComparison {
    /// property == this
    Equal(u64),

    /// property > this
    GreaterThan(u64),

    /// property >= this
    GreaterThanOrEqual(u64),

    /// property < this
    LessThan(u64),

    /// property <= this
    LessThanOrEqual(u64),

    /// property != this
    NotEqual(u64),
}

/// Comparison of database values ([`DbValue`]) used
/// by `key()` condition. Supports
/// the usual set of named comparisons: `==, !=, <, <=, >, >=`
/// plus `contains()`, `any()`, `starts_with()` and `ends_with()`.
/// The type of the operand (the value in the query) decides the type
/// of the comparison: the stored value is converted to it with the
/// lossless conversions of `DbValue` (`i64` <-> `u64`, `i64`/`u64` to
/// `f64` only within +-2^53, element by element for vectors) and then
/// compared within that type. When the stored value cannot be converted
/// (e.g. a negative `i64` to `u64`, an `f64` to an integer, a `string`
/// to a number) every comparison is `false` except `!=` which is always
/// the negation of `==` and so `true`. The key is never converted.
/// The `contains`, `any`, `starts_with` and `ends_with` comparisons also
/// allow the vectorized version of the base type. `contains` uses
/// universal (AND) semantics while `any` uses existential (OR) semantics.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub enum Comparison {
    /// property == this
    Equal(DbValue),

    /// property > this
    GreaterThan(DbValue),

    /// property >= this
    GreaterThanOrEqual(DbValue),

    /// property < this
    LessThan(DbValue),

    /// property <= this
    LessThanOrEqual(DbValue),

    /// property != this
    NotEqual(DbValue),

    /// property.contains(this)
    Contains(DbValue),

    /// property.starts_with(this)
    StartsWith(DbValue),

    /// property.ends_with(this)
    EndsWith(DbValue),

    /// property.any(this) - true if at least one element of `this`
    /// is present in the property. For scalar right-hand side,
    /// behaves identically to `Contains`. For vector right-hand
    /// side, uses existential (OR) semantics rather than universal
    /// (AND) semantics. Empty right-hand vector yields `false`.
    Any(DbValue),

    /// property matches regex pattern. The inner value must be
    /// `DbValue::String` holding a valid regex pattern. Non-string
    /// values or invalid patterns yield `false`. Requires `regex`
    /// feature to be enabled; without it the comparison always
    /// yields `false`.
    Regex(DbValue),
}

/// Comparison of a value stored under specific `key` to
/// a value using the comparison operator.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(agdb::DbSerialize)]
pub struct KeyValueComparison {
    /// Property key
    pub key: DbValue,

    /// Comparison operator (e.g. Equal, GreaterThan etc.)
    pub value: Comparison,
}

impl CountComparison {
    #[inline]
    pub(crate) fn compare_distance(&self, right: u64) -> SearchControl {
        match self {
            CountComparison::Equal(left) => match right.cmp(left) {
                std::cmp::Ordering::Less => SearchControl::Continue(false),
                std::cmp::Ordering::Equal => SearchControl::Stop(true),
                std::cmp::Ordering::Greater => SearchControl::Stop(false),
            },
            CountComparison::GreaterThan(left) => match right.cmp(left) {
                std::cmp::Ordering::Less | std::cmp::Ordering::Equal => {
                    SearchControl::Continue(false)
                }
                std::cmp::Ordering::Greater => SearchControl::Continue(true),
            },
            CountComparison::GreaterThanOrEqual(left) => match right.cmp(left) {
                std::cmp::Ordering::Less => SearchControl::Continue(false),
                std::cmp::Ordering::Greater | std::cmp::Ordering::Equal => {
                    SearchControl::Continue(true)
                }
            },
            CountComparison::LessThan(left) => match right.cmp(left) {
                std::cmp::Ordering::Less => SearchControl::Continue(true),
                std::cmp::Ordering::Greater | std::cmp::Ordering::Equal => {
                    SearchControl::Stop(false)
                }
            },
            CountComparison::LessThanOrEqual(left) => match right.cmp(left) {
                std::cmp::Ordering::Less | std::cmp::Ordering::Equal => {
                    SearchControl::Continue(true)
                }
                std::cmp::Ordering::Greater => SearchControl::Stop(false),
            },
            CountComparison::NotEqual(left) => match right.cmp(left) {
                std::cmp::Ordering::Less | std::cmp::Ordering::Greater => {
                    SearchControl::Continue(true)
                }
                std::cmp::Ordering::Equal => SearchControl::Continue(false),
            },
        }
    }

    #[inline]
    pub(crate) fn compare(&self, left: u64) -> bool {
        match self {
            CountComparison::Equal(right) => left == *right,
            CountComparison::GreaterThan(right) => left > *right,
            CountComparison::GreaterThanOrEqual(right) => left >= *right,
            CountComparison::LessThan(right) => left < *right,
            CountComparison::LessThanOrEqual(right) => left <= *right,
            CountComparison::NotEqual(right) => left != *right,
        }
    }
}

impl Comparison {
    pub(crate) fn compare(&self, left: &DbValue) -> bool {
        match self {
            Comparison::Equal(right) => equals(left, right),
            Comparison::NotEqual(right) => !equals(left, right),
            Comparison::GreaterThan(right) => order(left, right).is_some_and(Ordering::is_gt),
            Comparison::GreaterThanOrEqual(right) => {
                order(left, right).is_some_and(Ordering::is_ge)
            }
            Comparison::LessThan(right) => order(left, right).is_some_and(Ordering::is_lt),
            Comparison::LessThanOrEqual(right) => order(left, right).is_some_and(Ordering::is_le),
            Comparison::Contains(right)
            | Comparison::StartsWith(right)
            | Comparison::EndsWith(right)
            | Comparison::Any(right) => {
                if same_type(left, right) {
                    self.collection(left, right)
                } else {
                    let right = widen(left, right);
                    align(left, &right).is_some_and(|left| self.collection(&left, &right))
                }
            }
            #[cfg(feature = "regex")]
            Comparison::Regex(right) => match (left, right) {
                (DbValue::String(left), DbValue::String(pattern)) => regex_is_match(pattern, left),
                (DbValue::VecString(left), DbValue::String(pattern)) => {
                    left.iter().any(|s| regex_is_match(pattern, s))
                }
                _ => false,
            },
            #[cfg(not(feature = "regex"))]
            Comparison::Regex(_) => false,
        }
    }

    fn collection(&self, left: &DbValue, right: &DbValue) -> bool {
        match self {
            Comparison::Contains(_) => match (left, right) {
                (DbValue::String(left), DbValue::String(right)) => left.contains(right),
                (DbValue::String(left), DbValue::VecString(right)) => {
                    right.iter().all(|x| left.contains(x))
                }
                (DbValue::VecI64(left), DbValue::I64(right)) => left.contains(right),
                (DbValue::VecI64(left), DbValue::VecI64(right)) => {
                    right.iter().all(|x| left.contains(x))
                }
                (DbValue::VecU64(left), DbValue::U64(right)) => left.contains(right),
                (DbValue::VecU64(left), DbValue::VecU64(right)) => {
                    right.iter().all(|x| left.contains(x))
                }
                (DbValue::VecF64(left), DbValue::F64(right)) => left.contains(right),
                (DbValue::VecF64(left), DbValue::VecF64(right)) => {
                    right.iter().all(|x| left.contains(x))
                }
                (DbValue::VecString(left), DbValue::String(right)) => left.contains(right),
                (DbValue::VecString(left), DbValue::VecString(right)) => {
                    right.iter().all(|x| left.contains(x))
                }
                (DbValue::VecDbValue(left), DbValue::VecDbValue(right)) => {
                    right.iter().all(|x| left.iter().any(|y| equals(y, x)))
                }
                (DbValue::VecDbValue(left), right) => left.iter().any(|y| equals(y, right)),
                _ => false,
            },

            Comparison::StartsWith(_) => match (left, right) {
                (DbValue::String(left), DbValue::String(right)) => left.starts_with(right),
                (DbValue::String(left), DbValue::VecString(right)) => {
                    left.starts_with(&right.concat())
                }
                (DbValue::VecI64(left), DbValue::I64(right)) => left.starts_with(&[*right]),
                (DbValue::VecI64(left), DbValue::VecI64(right)) => left.starts_with(right),
                (DbValue::VecU64(left), DbValue::U64(right)) => left.starts_with(&[*right]),
                (DbValue::VecU64(left), DbValue::VecU64(right)) => left.starts_with(right),
                (DbValue::VecF64(left), DbValue::F64(right)) => left.starts_with(&[*right]),
                (DbValue::VecF64(left), DbValue::VecF64(right)) => left.starts_with(right),
                (DbValue::VecString(left), DbValue::String(right)) => left.first() == Some(right),
                (DbValue::VecString(left), DbValue::VecString(right)) => left.starts_with(right),
                (DbValue::VecDbValue(left), DbValue::VecDbValue(right)) => {
                    left.len() >= right.len() && left.iter().zip(right).all(|(l, r)| equals(l, r))
                }
                (DbValue::VecDbValue(left), right) => {
                    left.first().is_some_and(|first| equals(first, right))
                }
                _ => false,
            },

            Comparison::EndsWith(_) => match (left, right) {
                (DbValue::String(left), DbValue::String(right)) => left.ends_with(right),
                (DbValue::String(left), DbValue::VecString(right)) => {
                    left.ends_with(&right.concat())
                }
                (DbValue::VecI64(left), DbValue::I64(right)) => left.ends_with(&[*right]),
                (DbValue::VecI64(left), DbValue::VecI64(right)) => left.ends_with(right),
                (DbValue::VecU64(left), DbValue::U64(right)) => left.ends_with(&[*right]),
                (DbValue::VecU64(left), DbValue::VecU64(right)) => left.ends_with(right),
                (DbValue::VecF64(left), DbValue::F64(right)) => left.ends_with(&[*right]),
                (DbValue::VecF64(left), DbValue::VecF64(right)) => left.ends_with(right),
                (DbValue::VecString(left), DbValue::String(right)) => left.last() == Some(right),
                (DbValue::VecString(left), DbValue::VecString(right)) => left.ends_with(right),
                (DbValue::VecDbValue(left), DbValue::VecDbValue(right)) => {
                    left.len() >= right.len()
                        && left[left.len() - right.len()..]
                            .iter()
                            .zip(right)
                            .all(|(l, r)| equals(l, r))
                }
                (DbValue::VecDbValue(left), right) => {
                    left.last().is_some_and(|last| equals(last, right))
                }
                _ => false,
            },

            _ => match (left, right) {
                (DbValue::String(left), DbValue::String(right)) => left.contains(right),
                (DbValue::String(left), DbValue::VecString(right)) => {
                    right.iter().any(|x| left.contains(x))
                }
                (DbValue::I64(left), DbValue::VecI64(right)) => right.contains(left),
                (DbValue::VecI64(left), DbValue::I64(right)) => left.contains(right),
                (DbValue::VecI64(left), DbValue::VecI64(right)) => {
                    right.iter().any(|x| left.contains(x))
                }
                (DbValue::U64(left), DbValue::VecU64(right)) => right.contains(left),
                (DbValue::VecU64(left), DbValue::U64(right)) => left.contains(right),
                (DbValue::VecU64(left), DbValue::VecU64(right)) => {
                    right.iter().any(|x| left.contains(x))
                }
                (DbValue::F64(left), DbValue::VecF64(right)) => right.contains(left),
                (DbValue::VecF64(left), DbValue::F64(right)) => left.contains(right),
                (DbValue::VecF64(left), DbValue::VecF64(right)) => {
                    right.iter().any(|x| left.contains(x))
                }
                (DbValue::VecString(left), DbValue::String(right)) => left.contains(right),
                (DbValue::VecString(left), DbValue::VecString(right)) => {
                    right.iter().any(|x| left.contains(x))
                }
                (DbValue::VecDbValue(left), DbValue::VecDbValue(right)) => {
                    right.iter().any(|x| left.iter().any(|y| equals(y, x)))
                }
                (DbValue::VecDbValue(left), right) => left.iter().any(|y| equals(y, right)),
                _ => false,
            },
        }
    }

    pub(crate) fn value(&self) -> &DbValue {
        match self {
            Comparison::Equal(value)
            | Comparison::GreaterThan(value)
            | Comparison::GreaterThanOrEqual(value)
            | Comparison::LessThan(value)
            | Comparison::LessThanOrEqual(value)
            | Comparison::NotEqual(value)
            | Comparison::Contains(value)
            | Comparison::StartsWith(value)
            | Comparison::EndsWith(value)
            | Comparison::Any(value)
            | Comparison::Regex(value) => value,
        }
    }
}

fn same_type(left: &DbValue, right: &DbValue) -> bool {
    discriminant(left) == discriminant(right)
}

#[inline]
fn equals(left: &DbValue, right: &DbValue) -> bool {
    if same_type(left, right) {
        return left == right;
    }

    equals_converted(left, right)
}

#[inline(never)]
fn equals_converted(left: &DbValue, right: &DbValue) -> bool {
    let right = widen(left, right);
    align(left, &right).is_some_and(|left| same_type(&left, &right) && *left == *right)
}

fn order(left: &DbValue, right: &DbValue) -> Option<Ordering> {
    if matches!(left, DbValue::None) || matches!(right, DbValue::None) {
        return None;
    }

    if same_type(left, right) {
        return Some(left.cmp(right));
    }

    order_converted(left, right)
}

#[inline(never)]
fn order_converted(left: &DbValue, right: &DbValue) -> Option<Ordering> {
    let right = widen(left, right);
    align(left, &right)
        .filter(|left| same_type(left, &right))
        .map(|left| (*left).cmp(&right))
}

#[inline(never)]
fn widen<'a>(left: &DbValue, right: &'a DbValue) -> Cow<'a, DbValue> {
    let widened = match (left, right) {
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::I64(_) | DbValue::U64(_)) => {
            right.to_f64().ok().map(DbValue::F64)
        }
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::VecI64(v)) => v
            .iter()
            .map(|x| DbValue::I64(*x).to_f64().ok())
            .collect::<Option<_>>()
            .map(DbValue::VecF64),
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::VecU64(v)) => v
            .iter()
            .map(|x| DbValue::U64(*x).to_f64().ok())
            .collect::<Option<_>>()
            .map(DbValue::VecF64),
        _ => None,
    };

    widened.map_or(Cow::Borrowed(right), Cow::Owned)
}

/// Converts the stored `left` to the type of the query operand `right` (the
/// operand's numeric type wins, scalar to scalar and vector to vector) with
/// the lossless conversions of `DbValue`. `None` if it cannot be converted.
/// Operands of other types are passed through for the caller to reject.
#[inline(never)]
fn align<'a>(left: &'a DbValue, right: &DbValue) -> Option<Cow<'a, DbValue>> {
    let converted = match (right, left) {
        (DbValue::I64(_) | DbValue::VecI64(_), DbValue::I64(_) | DbValue::VecI64(_))
        | (DbValue::U64(_) | DbValue::VecU64(_), DbValue::U64(_) | DbValue::VecU64(_))
        | (DbValue::F64(_) | DbValue::VecF64(_), DbValue::F64(_) | DbValue::VecF64(_)) => {
            return Some(Cow::Borrowed(left));
        }
        (DbValue::I64(_) | DbValue::VecI64(_), DbValue::U64(_)) => {
            DbValue::I64(left.to_i64().ok()?)
        }
        (DbValue::U64(_) | DbValue::VecU64(_), DbValue::I64(_)) => {
            DbValue::U64(left.to_u64().ok()?)
        }
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::I64(_) | DbValue::U64(_)) => {
            DbValue::F64(left.to_f64().ok()?)
        }
        (DbValue::I64(_) | DbValue::VecI64(_), DbValue::VecU64(v)) => DbValue::VecI64(
            v.iter()
                .map(|x| i64::try_from(*x).ok())
                .collect::<Option<_>>()?,
        ),
        (DbValue::U64(_) | DbValue::VecU64(_), DbValue::VecI64(v)) => DbValue::VecU64(
            v.iter()
                .map(|x| u64::try_from(*x).ok())
                .collect::<Option<_>>()?,
        ),
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::VecI64(v)) => DbValue::VecF64(
            v.iter()
                .map(|x| DbValue::I64(*x).to_f64().ok())
                .collect::<Option<_>>()?,
        ),
        (DbValue::F64(_) | DbValue::VecF64(_), DbValue::VecU64(v)) => DbValue::VecF64(
            v.iter()
                .map(|x| DbValue::U64(*x).to_f64().ok())
                .collect::<Option<_>>()?,
        ),
        (
            DbValue::I64(_)
            | DbValue::U64(_)
            | DbValue::F64(_)
            | DbValue::VecI64(_)
            | DbValue::VecU64(_)
            | DbValue::VecF64(_),
            DbValue::VecDbValue(_),
        )
        | (
            DbValue::Bytes(_)
            | DbValue::String(_)
            | DbValue::VecString(_)
            | DbValue::VecDbValue(_)
            | DbValue::None,
            _,
        ) => return Some(Cow::Borrowed(left)),
        _ => return None,
    };

    Some(Cow::Owned(converted))
}

/// The stored values of other types than `value` that a comparison for
/// equality with `value` matches too, for the lookups in an index.
pub(crate) fn equal_variants(value: &DbValue) -> Vec<DbValue> {
    let candidates = match value {
        DbValue::I64(v) => vec![
            u64::try_from(*v).ok().map(DbValue::U64),
            value.to_f64().ok().map(DbValue::F64),
        ],
        DbValue::U64(v) => vec![
            i64::try_from(*v).ok().map(DbValue::I64),
            value.to_f64().ok().map(DbValue::F64),
        ],
        DbValue::F64(v) => {
            let v = v.to_f64();
            vec![Some(DbValue::I64(v as i64)), Some(DbValue::U64(v as u64))]
        }
        DbValue::VecI64(v) => vec![
            v.iter()
                .map(|x| u64::try_from(*x).ok())
                .collect::<Option<_>>()
                .map(DbValue::VecU64),
            v.iter()
                .map(|x| DbValue::I64(*x).to_f64().ok())
                .collect::<Option<_>>()
                .map(DbValue::VecF64),
        ],
        DbValue::VecU64(v) => vec![
            v.iter()
                .map(|x| i64::try_from(*x).ok())
                .collect::<Option<_>>()
                .map(DbValue::VecI64),
            v.iter()
                .map(|x| DbValue::U64(*x).to_f64().ok())
                .collect::<Option<_>>()
                .map(DbValue::VecF64),
        ],
        DbValue::VecF64(v) => vec![
            Some(DbValue::VecI64(
                v.iter().map(|x| x.to_f64() as i64).collect(),
            )),
            Some(DbValue::VecU64(
                v.iter().map(|x| x.to_f64() as u64).collect(),
            )),
        ],
        _ => vec![],
    };

    candidates
        .into_iter()
        .flatten()
        .filter(|candidate| equals(candidate, value))
        .collect()
}

#[cfg(feature = "regex")]
fn regex_is_match(pattern: &str, text: &str) -> bool {
    const MAX_ENTRIES: usize = 64;

    struct RegexCache {
        entries: [Option<(String, regex::Regex)>; MAX_ENTRIES],
        len: usize,
    }

    impl RegexCache {
        fn new() -> Self {
            Self {
                entries: [const { None }; MAX_ENTRIES],
                len: 0,
            }
        }

        fn get(&mut self, pattern: &str) -> Option<&regex::Regex> {
            let idx = self.entries[..self.len]
                .iter()
                .rposition(|e| e.as_ref().is_some_and(|(p, _)| p == pattern))?;

            // Move to the tail if not already there.
            if idx < self.len - 1 {
                self.entries[idx..self.len].rotate_left(1);
            }

            self.entries[self.len - 1].as_ref().map(|(_, re)| re)
        }

        fn insert(&mut self, pattern: String, re: regex::Regex) {
            if self.len >= MAX_ENTRIES {
                // Shift left — oldest at [0] is overwritten.
                self.entries.rotate_left(1);
                self.entries[MAX_ENTRIES - 1] = Some((pattern, re));
            } else {
                self.entries[self.len] = Some((pattern, re));
                self.len += 1;
            }
        }
    }

    thread_local! {
        static CACHE: std::cell::RefCell<RegexCache> =
            std::cell::RefCell::new(RegexCache::new());
    }

    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();

        if let Some(re) = cache.get(pattern) {
            return re.is_match(text);
        }

        match regex::Regex::new(pattern) {
            Ok(re) => {
                let result = re.is_match(text);
                cache.insert(pattern.to_owned(), re);
                result
            }
            Err(_) => false,
        }
    })
}

impl From<u64> for CountComparison {
    fn from(value: u64) -> Self {
        CountComparison::Equal(value)
    }
}

impl<T: Into<DbValue>> From<T> for Comparison {
    fn from(value: T) -> Self {
        Comparison::Equal(value.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::test_helpers::*;
    use SearchControl::Continue;
    use SearchControl::Stop;

    fn condition(data: QueryConditionData) -> QueryCondition {
        QueryCondition {
            logic: QueryConditionLogic::And,
            modifier: QueryConditionModifier::None,
            data,
        }
    }

    fn strings(values: &[&str]) -> DbValue {
        DbValue::VecString(values.iter().map(|s| s.to_string()).collect())
    }

    fn every_comparison(value: DbValue) -> Vec<Comparison> {
        vec![
            Comparison::Equal(value.clone()),
            Comparison::GreaterThan(value.clone()),
            Comparison::GreaterThanOrEqual(value.clone()),
            Comparison::LessThan(value.clone()),
            Comparison::LessThanOrEqual(value.clone()),
            Comparison::NotEqual(value.clone()),
            Comparison::Contains(value.clone()),
            Comparison::StartsWith(value.clone()),
            Comparison::EndsWith(value.clone()),
            Comparison::Any(value.clone()),
            Comparison::Regex(value),
        ]
    }

    fn check(comparison: Comparison, cases: &[(DbValue, bool)]) {
        for (left, expected) in cases {
            assert_eq!(
                comparison.compare(left),
                *expected,
                "{comparison:?} on {left:?}"
            );
        }
    }

    mod query_condition_logic {
        use super::*;

        #[test]
        fn query_condition_logic_should_clone_copy_compare_and_debug_print() {
            let and = QueryConditionLogic::And;
            let copy = and;

            derives(and, QueryConditionLogic::Or);
            assert_eq!(and, copy);
            assert_eq!(format!("{and:?}"), "And");
            assert_eq!(format!("{:?}", QueryConditionLogic::Or), "Or");
        }

        #[test]
        fn query_condition_logic_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&QueryConditionLogic::And);
            agdb_round_trip(&QueryConditionLogic::Or);
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_condition_logic_should_round_trip_through_serde() {
            assert_eq!(serde_round_trip(&QueryConditionLogic::And), "\"And\"");
            assert_eq!(serde_round_trip(&QueryConditionLogic::Or), "\"Or\"");
        }
    }

    mod query_condition_modifier {
        use super::*;

        #[test]
        fn query_condition_modifier_should_clone_copy_compare_and_debug_print() {
            let beyond = QueryConditionModifier::Beyond;
            let copy = beyond;

            derives(beyond, QueryConditionModifier::NotBeyond);
            assert_eq!(beyond, copy);
            assert_ne!(QueryConditionModifier::None, QueryConditionModifier::Not);
            assert_eq!(format!("{beyond:?}"), "Beyond");
        }

        #[test]
        fn query_condition_modifier_should_round_trip_through_agdb_serialize() {
            for modifier in [
                QueryConditionModifier::None,
                QueryConditionModifier::Beyond,
                QueryConditionModifier::Not,
                QueryConditionModifier::NotBeyond,
            ] {
                agdb_round_trip(&modifier);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_condition_modifier_should_round_trip_through_serde() {
            for modifier in [
                QueryConditionModifier::None,
                QueryConditionModifier::Beyond,
                QueryConditionModifier::Not,
                QueryConditionModifier::NotBeyond,
            ] {
                serde_round_trip(&modifier);
            }
        }
    }

    mod query_condition_data {
        use super::*;

        fn every_data() -> Vec<QueryConditionData> {
            vec![
                QueryConditionData::Distance(CountComparison::Equal(1)),
                QueryConditionData::Edge,
                QueryConditionData::EdgeCount(CountComparison::GreaterThan(1)),
                QueryConditionData::EdgeCountFrom(CountComparison::LessThan(1)),
                QueryConditionData::EdgeCountTo(CountComparison::NotEqual(1)),
                QueryConditionData::Ids(vec![1.into(), "a".into()]),
                QueryConditionData::KeyValue(KeyValueComparison {
                    key: "k".into(),
                    value: Comparison::Equal(1.into()),
                }),
                QueryConditionData::Keys(vec!["k".into()]),
                QueryConditionData::Node,
                QueryConditionData::Where(vec![condition(QueryConditionData::Node)]),
            ]
        }

        #[test]
        fn query_condition_data_should_clone_compare_and_debug_print() {
            let every = every_data();

            for (index, data) in every.iter().enumerate() {
                assert_eq!(&data.clone(), data, "data: {index}");
                assert!(!format!("{data:?}").is_empty(), "data: {index}");
                assert_ne!(data, &every[(index + 1) % every.len()], "data: {index}");
            }
        }

        #[test]
        fn query_condition_data_should_round_trip_through_agdb_serialize() {
            for data in every_data() {
                agdb_round_trip(&data);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_condition_data_should_round_trip_through_serde() {
            for data in every_data() {
                serde_round_trip(&data);
            }
        }
    }

    mod query_condition {
        use super::*;

        fn nested() -> QueryCondition {
            QueryCondition {
                logic: QueryConditionLogic::Or,
                modifier: QueryConditionModifier::NotBeyond,
                data: QueryConditionData::Where(vec![condition(QueryConditionData::Edge)]),
            }
        }

        #[test]
        fn query_condition_should_clone_compare_and_debug_print() {
            derives(nested(), condition(QueryConditionData::Edge));
            assert_ne!(
                condition(QueryConditionData::Edge),
                QueryCondition {
                    logic: QueryConditionLogic::Or,
                    ..condition(QueryConditionData::Edge)
                }
            );
            assert_ne!(
                condition(QueryConditionData::Edge),
                QueryCondition {
                    modifier: QueryConditionModifier::Not,
                    ..condition(QueryConditionData::Edge)
                }
            );
        }

        #[test]
        fn query_condition_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&condition(QueryConditionData::Node));
            agdb_round_trip(&nested());
        }

        #[cfg(feature = "serde")]
        #[test]
        fn query_condition_should_round_trip_through_serde() {
            serde_round_trip(&condition(QueryConditionData::Node));
            serde_round_trip(&nested());
        }

        mod is_plain {
            use super::*;

            #[test]
            fn is_plain_should_hold_for_element_data_with_none_or_not() {
                let data = [
                    QueryConditionData::Edge,
                    QueryConditionData::EdgeCount(CountComparison::Equal(1)),
                    QueryConditionData::EdgeCountFrom(CountComparison::Equal(1)),
                    QueryConditionData::EdgeCountTo(CountComparison::Equal(1)),
                    QueryConditionData::Ids(vec![QueryId::from(1)]),
                    QueryConditionData::KeyValue(KeyValueComparison {
                        key: "k".into(),
                        value: Comparison::Equal(1.into()),
                    }),
                    QueryConditionData::Keys(vec!["k".into()]),
                    QueryConditionData::Node,
                ];

                for data in data {
                    for (modifier, plain) in [
                        (QueryConditionModifier::None, true),
                        (QueryConditionModifier::Not, true),
                        (QueryConditionModifier::Beyond, false),
                        (QueryConditionModifier::NotBeyond, false),
                    ] {
                        let condition = QueryCondition {
                            modifier,
                            ..condition(data.clone())
                        };
                        assert_eq!(condition.is_plain(), plain, "{condition:?}");
                    }
                }
            }

            #[test]
            fn is_plain_of_distance_or_where_should_be_false() {
                assert!(
                    !condition(QueryConditionData::Distance(CountComparison::Equal(1))).is_plain()
                );
                assert!(!nested().is_plain());
                assert!(!condition(QueryConditionData::Where(vec![])).is_plain());
            }
        }
    }

    mod count_comparison {
        use super::*;

        const EVERY: fn(u64) -> [CountComparison; 6] = |v| {
            [
                CountComparison::Equal(v),
                CountComparison::GreaterThan(v),
                CountComparison::GreaterThanOrEqual(v),
                CountComparison::LessThan(v),
                CountComparison::LessThanOrEqual(v),
                CountComparison::NotEqual(v),
            ]
        };

        #[test]
        fn count_comparison_should_clone_compare_and_debug_print() {
            for (index, comparison) in EVERY(2).iter().enumerate() {
                assert_eq!(&comparison.clone(), comparison);
                assert_ne!(comparison, &EVERY(3)[index]);
                assert_ne!(comparison, &EVERY(2)[(index + 1) % 6]);
                assert!(!format!("{comparison:?}").is_empty());
            }
        }

        #[test]
        fn count_comparison_should_round_trip_through_agdb_serialize() {
            for comparison in EVERY(u64::MAX) {
                agdb_round_trip(&comparison);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn count_comparison_should_round_trip_through_serde() {
            for comparison in EVERY(u64::MAX) {
                serde_round_trip(&comparison);
            }
        }

        mod compare_distance {
            use super::*;

            #[test]
            fn compare_distance_should_decide_whether_to_continue_the_search() {
                use CountComparison::{
                    Equal, GreaterThan, GreaterThanOrEqual, LessThan, LessThanOrEqual, NotEqual,
                };

                assert_eq!(Equal(2).compare_distance(3), Stop(false));
                assert_eq!(Equal(2).compare_distance(2), Stop(true));
                assert_eq!(Equal(2).compare_distance(1), Continue(false));
                assert_eq!(NotEqual(2).compare_distance(3), Continue(true));
                assert_eq!(NotEqual(2).compare_distance(2), Continue(false));
                assert_eq!(NotEqual(2).compare_distance(1), Continue(true));
                assert_eq!(GreaterThan(2).compare_distance(3), Continue(true));
                assert_eq!(GreaterThan(2).compare_distance(2), Continue(false));
                assert_eq!(GreaterThan(2).compare_distance(1), Continue(false));
                assert_eq!(GreaterThanOrEqual(2).compare_distance(3), Continue(true));
                assert_eq!(GreaterThanOrEqual(2).compare_distance(2), Continue(true));
                assert_eq!(GreaterThanOrEqual(2).compare_distance(1), Continue(false));
                assert_eq!(LessThan(2).compare_distance(3), Stop(false));
                assert_eq!(LessThan(2).compare_distance(2), Stop(false));
                assert_eq!(LessThan(2).compare_distance(1), Continue(true));
                assert_eq!(LessThanOrEqual(2).compare_distance(3), Stop(false));
                assert_eq!(LessThanOrEqual(2).compare_distance(2), Continue(true));
                assert_eq!(LessThanOrEqual(2).compare_distance(1), Continue(true));
            }

            #[test]
            fn compare_distance_at_bounds_should_not_overflow() {
                use CountComparison::{
                    Equal, GreaterThan, GreaterThanOrEqual, LessThan, LessThanOrEqual,
                };

                assert_eq!(LessThan(0).compare_distance(0), Stop(false));
                assert_eq!(LessThanOrEqual(0).compare_distance(0), Continue(true));
                assert_eq!(Equal(0).compare_distance(0), Stop(true));
                assert_eq!(
                    GreaterThan(u64::MAX).compare_distance(u64::MAX),
                    Continue(false)
                );
                assert_eq!(
                    GreaterThanOrEqual(u64::MAX).compare_distance(u64::MAX),
                    Continue(true)
                );
                assert_eq!(Equal(u64::MAX).compare_distance(0), Continue(false));
            }
        }

        mod compare {
            use super::*;

            #[test]
            fn compare_should_apply_the_operator() {
                use CountComparison::{
                    Equal, GreaterThan, GreaterThanOrEqual, LessThan, LessThanOrEqual, NotEqual,
                };

                for (comparison, below, equal, above) in [
                    (Equal(2), false, true, false),
                    (NotEqual(2), true, false, true),
                    (GreaterThan(2), false, false, true),
                    (GreaterThanOrEqual(2), false, true, true),
                    (LessThan(2), true, false, false),
                    (LessThanOrEqual(2), true, true, false),
                ] {
                    assert_eq!(comparison.compare(1), below, "{comparison:?} 1");
                    assert_eq!(comparison.compare(2), equal, "{comparison:?} 2");
                    assert_eq!(comparison.compare(3), above, "{comparison:?} 3");
                }
            }

            #[test]
            fn compare_at_bounds_should_not_overflow() {
                use CountComparison::{
                    Equal, GreaterThan, GreaterThanOrEqual, LessThan, LessThanOrEqual, NotEqual,
                };

                assert!(LessThan(1).compare(0));
                assert!(!LessThan(0).compare(0));
                assert!(LessThanOrEqual(0).compare(0));
                assert!(GreaterThan(0).compare(u64::MAX));
                assert!(!GreaterThan(u64::MAX).compare(u64::MAX));
                assert!(GreaterThanOrEqual(u64::MAX).compare(u64::MAX));
                assert!(Equal(u64::MAX).compare(u64::MAX));
                assert!(NotEqual(u64::MAX).compare(0));
            }
        }

        mod from {
            use super::*;

            #[test]
            fn from_u64_should_be_equal() {
                assert_eq!(CountComparison::from(3), CountComparison::Equal(3));
                assert_eq!(
                    CountComparison::from(u64::MAX),
                    CountComparison::Equal(u64::MAX)
                );
            }
        }
    }

    mod comparison {
        use super::*;

        #[test]
        fn comparison_should_clone_compare_and_debug_print() {
            let every = every_comparison(1.into());

            for (index, comparison) in every.iter().enumerate() {
                assert_eq!(&comparison.clone(), comparison);
                assert_ne!(comparison, &every[(index + 1) % every.len()]);
                assert_ne!(comparison, &every_comparison(2.into())[index]);
                assert!(!format!("{comparison:?}").is_empty());
            }
        }

        #[test]
        fn comparison_should_round_trip_through_agdb_serialize() {
            for comparison in every_comparison(strings(&["a", "b"])) {
                agdb_round_trip(&comparison);
            }
        }

        #[cfg(feature = "serde")]
        #[test]
        fn comparison_should_round_trip_through_serde() {
            for comparison in every_comparison(strings(&["a", "b"])) {
                serde_round_trip(&comparison);
            }
        }

        mod from {
            use super::*;

            #[test]
            fn from_value_should_be_equal() {
                assert_eq!(Comparison::from(1), Comparison::Equal(1.into()));
                assert_eq!(Comparison::from("a"), Comparison::Equal("a".into()));
                assert_eq!(Comparison::from(1.5), Comparison::Equal(1.5.into()));
                assert_eq!(
                    Comparison::from(DbValue::None),
                    Comparison::Equal(DbValue::None)
                );
                assert_eq!(
                    Comparison::from(vec![1_u64]),
                    Comparison::Equal(vec![1_u64].into())
                );
            }
        }

        mod value {
            use super::*;

            #[test]
            fn value_should_return_the_inner_value_of_every_variant() {
                for comparison in every_comparison(DbValue::U64(7)) {
                    assert_eq!(comparison.value(), &DbValue::U64(7), "{comparison:?}");
                }
            }
        }

        mod compare {
            use super::*;

            #[test]
            fn compare_equal_should_match_same_type_and_value() {
                check(
                    Comparison::Equal(1.into()),
                    &[
                        (1.into(), true),
                        (2.into(), false),
                        (1_u64.into(), true),
                        (1.0.into(), true),
                        (1.5.into(), false),
                        ("1".into(), false),
                        (vec![1].into(), false),
                        (DbValue::None, false),
                    ],
                );
                check(
                    Comparison::Equal(vec![1_u8, 2].into()),
                    &[
                        (vec![1_u8, 2].into(), true),
                        (vec![1_u8].into(), false),
                        (vec![1_i64, 2].into(), false),
                    ],
                );
                check(
                    Comparison::Equal("".into()),
                    &[
                        ("".into(), true),
                        (" ".into(), false),
                        (DbValue::None, false),
                    ],
                );
                check(
                    Comparison::Equal(DbValue::VecDbValue(vec![])),
                    &[
                        (DbValue::VecDbValue(vec![]), true),
                        (vec![0_i64; 0].into(), false),
                        (DbValue::None, false),
                    ],
                );
            }

            #[test]
            fn compare_equal_none_should_match_only_none() {
                let equal = Comparison::Equal(DbValue::None);
                let not_equal = Comparison::NotEqual(DbValue::None);

                assert!(equal.compare(&DbValue::None));
                assert!(!equal.compare(&0.into()));
                assert!(!equal.compare(&DbValue::VecDbValue(vec![])));
                assert!(!not_equal.compare(&DbValue::None));
                assert!(not_equal.compare(&0.into()));
                assert!(!Comparison::Equal(0.into()).compare(&DbValue::None));
                assert!(Comparison::NotEqual(0.into()).compare(&DbValue::None));
            }

            #[test]
            fn compare_equal_floats_should_use_total_ordering() {
                check(
                    Comparison::Equal(f64::NAN.into()),
                    &[(f64::NAN.into(), true), (f64::INFINITY.into(), false)],
                );
                check(
                    Comparison::Equal(0.0.into()),
                    &[(0.0.into(), true), ((-0.0).into(), false)],
                );
                check(
                    Comparison::NotEqual((-0.0).into()),
                    &[(0.0.into(), true), ((-0.0).into(), false)],
                );
            }

            #[test]
            fn compare_not_equal_should_negate_equal_for_every_type() {
                let values: Vec<DbValue> = vec![
                    vec![1_u8].into(),
                    1.into(),
                    1_u64.into(),
                    1.5.into(),
                    "a".into(),
                    vec![1_i64].into(),
                    vec![1_u64].into(),
                    vec![1.5].into(),
                    strings(&["a"]),
                    DbValue::VecDbValue(vec![1.into()]),
                    DbValue::None,
                ];

                for left in &values {
                    for right in &values {
                        assert_eq!(
                            Comparison::NotEqual(right.clone()).compare(left),
                            !Comparison::Equal(right.clone()).compare(left),
                            "{left:?} vs {right:?}"
                        );
                    }
                }
            }

            #[test]
            fn compare_ordering_should_match_the_value_ordering() {
                check(
                    Comparison::GreaterThan(2.into()),
                    &[(3.into(), true), (2.into(), false), (1.into(), false)],
                );
                check(
                    Comparison::GreaterThanOrEqual(2.into()),
                    &[(3.into(), true), (2.into(), true), (1.into(), false)],
                );
                check(
                    Comparison::LessThan(2.into()),
                    &[(3.into(), false), (2.into(), false), (1.into(), true)],
                );
                check(
                    Comparison::LessThanOrEqual(2.into()),
                    &[(3.into(), false), (2.into(), true), (1.into(), true)],
                );
                check(
                    Comparison::LessThan("b".into()),
                    &[("a".into(), true), ("b".into(), false), ("ab".into(), true)],
                );
                check(
                    Comparison::GreaterThan(vec![1, 2].into()),
                    &[
                        (vec![1, 3].into(), true),
                        (vec![1, 2, 0].into(), true),
                        (vec![1].into(), false),
                    ],
                );
            }

            #[test]
            fn compare_ordering_at_numeric_bounds_should_hold() {
                check(
                    Comparison::GreaterThan(i64::MIN.into()),
                    &[(i64::MIN.into(), false), ((i64::MIN + 1).into(), true)],
                );
                check(
                    Comparison::LessThanOrEqual(i64::MAX.into()),
                    &[(i64::MAX.into(), true), (0.into(), true)],
                );
                check(
                    Comparison::LessThan(u64::MAX.into()),
                    &[(u64::MAX.into(), false), ((u64::MAX - 1).into(), true)],
                );
                check(
                    Comparison::GreaterThanOrEqual(0_u64.into()),
                    &[(0_u64.into(), true), (u64::MAX.into(), true)],
                );
            }

            #[test]
            fn compare_ordering_floats_should_use_total_ordering() {
                check(
                    Comparison::GreaterThan(f64::INFINITY.into()),
                    &[(f64::NAN.into(), true), (f64::INFINITY.into(), false)],
                );
                check(
                    Comparison::LessThan(0.0.into()),
                    &[((-0.0).into(), true), (0.0.into(), false)],
                );
                check(
                    Comparison::LessThanOrEqual(f64::NEG_INFINITY.into()),
                    &[(f64::NEG_INFINITY.into(), true), (f64::MIN.into(), false)],
                );
                check(
                    Comparison::GreaterThanOrEqual(f64::MAX.into()),
                    &[(f64::MAX.into(), true), (f64::INFINITY.into(), true)],
                );
            }

            #[test]
            fn compare_ordering_across_types_should_convert_the_stored_value() {
                check(
                    Comparison::GreaterThan(1.into()),
                    &[
                        ("a".into(), false),
                        (2_u64.into(), true),
                        (1_u64.into(), false),
                        (u64::MAX.into(), false),
                        (2.5.into(), true),
                        (0.5.into(), false),
                        (vec![1_u8].into(), false),
                    ],
                );
                check(
                    Comparison::LessThan("a".into()),
                    &[(1.into(), false), (vec![1_i64].into(), false)],
                );
            }

            #[test]
            fn compare_scalars_should_convert_the_stored_value_to_the_i64_operand() {
                let big = DbValue::U64(u64::MAX);
                let cases = |ordered: bool| -> Vec<(DbValue, bool)> {
                    vec![
                        (6_u64.into(), ordered),
                        (5_u64.into(), false),
                        (big.clone(), false),
                        (9.0.into(), ordered),
                        ("9".into(), false),
                        (DbValue::None, false),
                    ]
                };

                check(Comparison::GreaterThan(5.into()), &cases(true));
                check(
                    Comparison::GreaterThanOrEqual(5.into()),
                    &[
                        (5_u64.into(), true),
                        (big.clone(), false),
                        (5.0.into(), true),
                    ],
                );
                check(
                    Comparison::LessThan(5.into()),
                    &[
                        (4_u64.into(), true),
                        (big.clone(), false),
                        (4.0.into(), true),
                    ],
                );
                check(
                    Comparison::LessThanOrEqual(5.into()),
                    &[
                        (5_u64.into(), true),
                        (6_u64.into(), false),
                        (big.clone(), false),
                    ],
                );
                check(
                    Comparison::Equal(5.into()),
                    &[
                        (5.into(), true),
                        (5_u64.into(), true),
                        (big.clone(), false),
                        (5.0.into(), true),
                        ("5".into(), false),
                        (vec![5].into(), false),
                    ],
                );
                check(
                    Comparison::NotEqual(5.into()),
                    &[
                        (5.into(), false),
                        (5_u64.into(), false),
                        (6_u64.into(), true),
                        (big, true),
                        (5.0.into(), false),
                        ("5".into(), true),
                        (DbValue::None, true),
                    ],
                );
            }

            #[test]
            fn compare_scalars_should_convert_the_stored_value_to_the_u64_operand() {
                check(
                    Comparison::Equal(5_u64.into()),
                    &[(5.into(), true), (5_u64.into(), true), ((-5).into(), false)],
                );
                check(
                    Comparison::LessThan(5_u64.into()),
                    &[(4.into(), true), ((-5).into(), false), (4_u64.into(), true)],
                );
                check(
                    Comparison::GreaterThan(5_u64.into()),
                    &[(6.into(), true), ((-5).into(), false), (5.into(), false)],
                );
                check(
                    Comparison::LessThanOrEqual(5_u64.into()),
                    &[(5.into(), true), (i64::MIN.into(), false)],
                );
                check(
                    Comparison::GreaterThanOrEqual(5_u64.into()),
                    &[(5.into(), true), (4.into(), false), (5.0.into(), true)],
                );
                check(
                    Comparison::NotEqual(5_u64.into()),
                    &[((-5).into(), true), (5.into(), false), (5.0.into(), false)],
                );
                check(
                    Comparison::Equal(u64::MAX.into()),
                    &[(u64::MAX.into(), true), (i64::MAX.into(), false)],
                );
            }

            #[test]
            fn compare_scalars_should_convert_the_stored_value_to_the_f64_operand() {
                let exact = 1_i64 << 53;

                check(
                    Comparison::Equal(5.0.into()),
                    &[
                        (5.into(), true),
                        (5_u64.into(), true),
                        (5.0.into(), true),
                        (6.into(), false),
                        ("5".into(), false),
                    ],
                );
                check(
                    Comparison::Equal((exact as f64).into()),
                    &[
                        (exact.into(), true),
                        ((exact as u64).into(), true),
                        ((exact + 1).into(), false),
                        (((exact as u64) + 1).into(), false),
                    ],
                );
                check(
                    Comparison::NotEqual((exact as f64).into()),
                    &[((exact + 1).into(), true), (exact.into(), false)],
                );
                check(
                    Comparison::LessThan(5.5.into()),
                    &[(5.into(), true), (6.into(), false), (5_u64.into(), true)],
                );
                check(
                    Comparison::GreaterThan(5.5.into()),
                    &[
                        (6.into(), true),
                        (5.into(), false),
                        (u64::MAX.into(), false),
                    ],
                );
                check(
                    Comparison::GreaterThanOrEqual(5.0.into()),
                    &[
                        (5.into(), true),
                        (4.into(), false),
                        ((exact + 1).into(), false),
                    ],
                );
                check(
                    Comparison::LessThanOrEqual(5.0.into()),
                    &[
                        (5.into(), true),
                        (6.into(), false),
                        ((-exact - 1).into(), false),
                    ],
                );
                check(
                    Comparison::Equal(f64::NAN.into()),
                    &[
                        (f64::NAN.into(), true),
                        (0.into(), false),
                        (0_u64.into(), false),
                    ],
                );
                check(
                    Comparison::Equal((-0.0).into()),
                    &[(0.into(), false), ((-0.0).into(), true)],
                );
                check(
                    Comparison::Equal(0.0.into()),
                    &[(0.into(), true), (0_u64.into(), true)],
                );
            }

            #[test]
            fn compare_integer_operands_should_compare_stored_floats_as_floats() {
                let exact = 1_i64 << 53;

                check(
                    Comparison::Equal(5.into()),
                    &[
                        (5.0.into(), true),
                        (5.5.into(), false),
                        ((-0.0).into(), false),
                    ],
                );
                check(
                    Comparison::Equal(5_u64.into()),
                    &[(5.0.into(), true), (5.5.into(), false)],
                );
                check(
                    Comparison::Equal(0.into()),
                    &[(0.0.into(), true), ((-0.0).into(), false)],
                );
                check(
                    Comparison::GreaterThan(5.into()),
                    &[(5.5.into(), true), (5.0.into(), false)],
                );
                check(
                    Comparison::GreaterThanOrEqual(5.into()),
                    &[(5.0.into(), true), (4.5.into(), false)],
                );
                check(
                    Comparison::LessThan(5_u64.into()),
                    &[(4.5.into(), true), (5.0.into(), false)],
                );
                check(
                    Comparison::LessThanOrEqual(5_u64.into()),
                    &[(5.0.into(), true), (5.5.into(), false)],
                );
                check(
                    Comparison::Equal((exact + 1).into()),
                    &[(((exact + 1) as f64).into(), false)],
                );
                check(
                    Comparison::Equal(u64::MAX.into()),
                    &[((u64::MAX as f64).into(), false)],
                );
                check(
                    Comparison::NotEqual(5.into()),
                    &[(5.0.into(), false), (f64::NAN.into(), true)],
                );
            }

            #[test]
            fn compare_non_numeric_operands_should_not_convert() {
                for comparison in [
                    Comparison::Equal("5".into()),
                    Comparison::GreaterThan("4".into()),
                    Comparison::LessThan("6".into()),
                    Comparison::Equal(vec![5_u8].into()),
                    Comparison::GreaterThan(vec![4_u8].into()),
                    Comparison::Equal(strings(&["5"])),
                    Comparison::Equal(DbValue::VecDbValue(vec![5.into()])),
                ] {
                    check(
                        comparison.clone(),
                        &[
                            (5.into(), false),
                            (5_u64.into(), false),
                            (5.0.into(), false),
                            (vec![5_i64].into(), false),
                            (DbValue::None, false),
                        ],
                    );
                }

                check(
                    Comparison::NotEqual("5".into()),
                    &[(5.into(), true), ("5".into(), false), (DbValue::None, true)],
                );
            }

            #[test]
            fn compare_vectors_should_convert_the_stored_vector_to_the_operand_type() {
                check(
                    Comparison::Equal(vec![1_i64, 2].into()),
                    &[
                        (vec![1_u64, 2].into(), true),
                        (vec![1_u64, u64::MAX].into(), false),
                        (vec![1_i64, 2].into(), true),
                        (vec![1.0, 2.0].into(), true),
                        (vec![1.0, 2.5].into(), false),
                    ],
                );
                check(
                    Comparison::Equal(vec![1_u64, 2].into()),
                    &[
                        (vec![1_i64, 2].into(), true),
                        (vec![1_i64, -2].into(), false),
                        (vec![1.0, 2.0].into(), true),
                    ],
                );
                check(
                    Comparison::Equal(vec![1.0, 2.0].into()),
                    &[
                        (vec![1_i64, 2].into(), true),
                        (vec![1_u64, 2].into(), true),
                        (vec![1_i64, 3].into(), false),
                        (vec![1_u64, u64::MAX].into(), false),
                        (vec![1_i64, (1 << 53) + 1].into(), false),
                    ],
                );
                check(
                    Comparison::NotEqual(vec![1_i64].into()),
                    &[
                        (vec![1_u64].into(), false),
                        (vec![u64::MAX].into(), true),
                        (vec![1.0].into(), false),
                        ("a".into(), true),
                    ],
                );
                check(
                    Comparison::LessThan(vec![2_i64].into()),
                    &[
                        (vec![1_u64].into(), true),
                        (vec![3_u64].into(), false),
                        (vec![u64::MAX].into(), false),
                        (vec![1.5].into(), true),
                    ],
                );
                check(
                    Comparison::GreaterThanOrEqual(vec![2_u64].into()),
                    &[(vec![2_i64].into(), true), (vec![-1_i64].into(), false)],
                );
            }

            #[test]
            fn compare_collection_comparisons_should_convert_the_stored_vector() {
                check(
                    Comparison::Contains(1.into()),
                    &[
                        (vec![1_u64, 2].into(), true),
                        (vec![2_u64].into(), false),
                        (vec![1_u64, u64::MAX].into(), false),
                        (vec![1.0, 2.0].into(), true),
                        (vec![1.5, 2.0].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(2.0.into()),
                    &[
                        (vec![1_i64, 2].into(), true),
                        (vec![1_u64, 2].into(), true),
                        (vec![1_u64, u64::MAX].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(vec![2_u64, 1].into()),
                    &[
                        (vec![1_i64, 2, 3].into(), true),
                        (vec![-1_i64, 2].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(1_u64.into()),
                    &[
                        (vec![1_i64, 2].into(), true),
                        (vec![2_i64, 1].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(vec![1_i64, 2].into()),
                    &[
                        (vec![1_u64, 2, 3].into(), true),
                        (vec![1_u64].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(2.0.into()),
                    &[
                        (vec![1_i64, 2].into(), true),
                        (vec![2_i64, 1].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(vec![1_i64, 2].into()),
                    &[
                        (vec![0_u64, 1, 2].into(), true),
                        (vec![1_u64, 2, 3].into(), false),
                    ],
                );
                check(
                    Comparison::Any(vec![9_i64, 2].into()),
                    &[
                        (vec![1_u64, 2].into(), true),
                        (vec![1_u64, 3].into(), false),
                        (2_u64.into(), true),
                        (3_u64.into(), false),
                        (u64::MAX.into(), false),
                        (2.0.into(), true),
                        (2.5.into(), false),
                    ],
                );
                check(
                    Comparison::Any(2_u64.into()),
                    &[(vec![1_i64, 2].into(), true), (vec![-2_i64].into(), false)],
                );
            }

            #[test]
            fn compare_mixed_vector_should_convert_each_element() {
                let mixed = |values: Vec<DbValue>| DbValue::VecDbValue(values);

                check(
                    Comparison::Contains(1_u64.into()),
                    &[
                        (mixed(vec![DbValue::I64(1), "a".into()]), true),
                        (mixed(vec![DbValue::I64(-1), "a".into()]), false),
                        (mixed(vec![]), false),
                    ],
                );
                check(
                    Comparison::Contains(mixed(vec![DbValue::U64(1), "a".into()])),
                    &[
                        (mixed(vec!["a".into(), DbValue::I64(1)]), true),
                        (mixed(vec!["a".into()]), false),
                    ],
                );
                check(
                    Comparison::StartsWith(mixed(vec![DbValue::U64(1), DbValue::I64(2)])),
                    &[
                        (
                            mixed(vec![DbValue::I64(1), DbValue::U64(2), "a".into()]),
                            true,
                        ),
                        (mixed(vec![DbValue::I64(1)]), false),
                    ],
                );
                check(
                    Comparison::StartsWith(1_u64.into()),
                    &[(mixed(vec![DbValue::I64(1)]), true), (mixed(vec![]), false)],
                );
                check(
                    Comparison::EndsWith(mixed(vec![DbValue::U64(2)])),
                    &[
                        (mixed(vec!["a".into(), DbValue::I64(2)]), true),
                        (mixed(vec![]), false),
                    ],
                );
                check(
                    Comparison::EndsWith(2_u64.into()),
                    &[
                        (mixed(vec!["a".into(), DbValue::I64(2)]), true),
                        (mixed(vec![]), false),
                    ],
                );
                check(
                    Comparison::Any(mixed(vec![DbValue::U64(2), "z".into()])),
                    &[
                        (mixed(vec![DbValue::I64(2)]), true),
                        (mixed(vec![DbValue::I64(3)]), false),
                    ],
                );
                check(
                    Comparison::Any(2_u64.into()),
                    &[
                        (mixed(vec![DbValue::I64(2)]), true),
                        (mixed(vec![DbValue::F64(2.0.into())]), true),
                        (mixed(vec![DbValue::F64(2.5.into())]), false),
                    ],
                );
            }

            #[test]
            fn compare_every_stored_and_operand_type_pair_should_be_consistent() {
                let values: Vec<DbValue> = vec![
                    vec![1_u8].into(),
                    1.into(),
                    (-1).into(),
                    1_u64.into(),
                    u64::MAX.into(),
                    1.0.into(),
                    1.5.into(),
                    f64::NAN.into(),
                    "1".into(),
                    vec![1_i64].into(),
                    vec![-1_i64].into(),
                    vec![1_u64].into(),
                    vec![1.0].into(),
                    strings(&["1"]),
                    DbValue::VecDbValue(vec![1.into()]),
                    DbValue::None,
                ];

                for left in &values {
                    for right in &values {
                        let r = |f: fn(DbValue) -> Comparison| f(right.clone()).compare(left);
                        let equal = r(Comparison::Equal);
                        let not_equal = r(Comparison::NotEqual);
                        let greater = r(Comparison::GreaterThan);
                        let greater_or_equal = r(Comparison::GreaterThanOrEqual);
                        let less = r(Comparison::LessThan);
                        let less_or_equal = r(Comparison::LessThanOrEqual);
                        let pair = format!("{left:?} vs {right:?}");

                        assert_eq!(not_equal, !equal, "{pair}");

                        if *left == DbValue::None || *right == DbValue::None {
                            assert!(!(greater || less || greater_or_equal || less_or_equal));
                            continue;
                        }

                        assert_eq!(greater_or_equal, greater || equal, "{pair}");
                        assert_eq!(less_or_equal, less || equal, "{pair}");
                        assert!(!(greater && less), "{pair}");
                        assert!(!(equal && (greater || less)), "{pair}");

                        if left == right {
                            assert!(equal && greater_or_equal && less_or_equal, "{pair}");
                        }
                    }
                }
            }

            #[test]
            fn compare_ordering_with_none_should_not_match() {
                let orderings: [fn(DbValue) -> Comparison; 4] = [
                    Comparison::GreaterThan,
                    Comparison::GreaterThanOrEqual,
                    Comparison::LessThan,
                    Comparison::LessThanOrEqual,
                ];

                for ordering in orderings {
                    assert!(!ordering(DbValue::None).compare(&DbValue::None));
                    assert!(!ordering(DbValue::None).compare(&0.into()));
                    assert!(!ordering(0.into()).compare(&DbValue::None));
                    assert!(!ordering("a".into()).compare(&DbValue::None));
                }

                assert!(Comparison::LessThanOrEqual(0.into()).compare(&0.into()));
            }

            #[test]
            fn compare_none_with_value_comparisons_should_not_match() {
                let comparisons: [fn(DbValue) -> Comparison; 5] = [
                    Comparison::Contains,
                    Comparison::StartsWith,
                    Comparison::EndsWith,
                    Comparison::Any,
                    Comparison::Regex,
                ];

                for comparison in comparisons {
                    assert!(!comparison(DbValue::None).compare(&DbValue::None));
                    assert!(!comparison(DbValue::None).compare(&"a".into()));
                    assert!(!comparison("a".into()).compare(&DbValue::None));
                }

                assert!(
                    Comparison::Contains(DbValue::None)
                        .compare(&DbValue::VecDbValue(vec![DbValue::None]))
                );
            }

            #[test]
            fn compare_contains_string_should_match_substring() {
                check(
                    Comparison::Contains("abc".into()),
                    &[
                        ("0abc123".into(), true),
                        ("abc".into(), true),
                        ("0bc123".into(), false),
                        ("".into(), false),
                        ("ABC".into(), false),
                    ],
                );
                check(
                    Comparison::Contains("".into()),
                    &[("".into(), true), ("a".into(), true)],
                );
                check(
                    Comparison::Contains(strings(&["ab", "23"])),
                    &[("0abc123".into(), true), ("0abc12".into(), false)],
                );
                check(
                    Comparison::Contains(strings(&[])),
                    &[("".into(), true), ("a".into(), true)],
                );
                check(
                    Comparison::Contains("é".into()),
                    &[("café".into(), true), ("cafe".into(), false)],
                );
            }

            #[test]
            fn compare_contains_vectors_should_match_elements() {
                check(
                    Comparison::Contains(1.into()),
                    &[
                        (vec![2, 1, 3].into(), true),
                        (vec![2, 3].into(), false),
                        (vec![0_i64; 0].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(vec![2, 3].into()),
                    &[(vec![3, 2].into(), true), (vec![1, 3].into(), false)],
                );
                check(
                    Comparison::Contains(1_u64.into()),
                    &[
                        (vec![2_u64, 1].into(), true),
                        (vec![2_u64, 3].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(vec![2_u64, 3].into()),
                    &[
                        (vec![2_u64, 1, 3].into(), true),
                        (vec![1_u64, 3].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(1.1.into()),
                    &[
                        (vec![2.1, 1.1].into(), true),
                        (vec![2.1, 3.3].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(vec![2.2, 3.3].into()),
                    &[
                        (vec![2.2, 1.1, 3.3].into(), true),
                        (vec![1.1, 3.3].into(), false),
                    ],
                );
                check(
                    Comparison::Contains("abc".into()),
                    &[
                        (strings(&["abc", "123"]), true),
                        (strings(&["0", "123"]), false),
                    ],
                );
                check(
                    Comparison::Contains(strings(&["abc", "123"])),
                    &[(strings(&["123", "abc"]), true), (strings(&["123"]), false)],
                );
            }

            #[test]
            fn compare_contains_empty_vector_should_match_any_vector() {
                check(
                    Comparison::Contains(vec![0_i64; 0].into()),
                    &[
                        (vec![1].into(), true),
                        (vec![0_i64; 0].into(), true),
                        (1.into(), false),
                    ],
                );
                check(
                    Comparison::Contains(DbValue::VecDbValue(vec![])),
                    &[(DbValue::VecDbValue(vec![1.into()]), true)],
                );
            }

            #[test]
            fn compare_contains_floats_should_use_total_ordering() {
                check(
                    Comparison::Contains(f64::NAN.into()),
                    &[
                        (vec![1.0, f64::NAN].into(), true),
                        (vec![1.0].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(0.0.into()),
                    &[(vec![-0.0].into(), false), (vec![0.0].into(), true)],
                );
            }

            #[test]
            fn compare_contains_db_value_vector_should_match_heterogeneous_elements() {
                let haystack = DbValue::VecDbValue(vec![1.into(), "hello".into(), 42_u64.into()]);

                check(Comparison::Contains(1.into()), &[(haystack.clone(), true)]);
                check(
                    Comparison::Contains("hello".into()),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::Contains(99.into()),
                    &[(haystack.clone(), false)],
                );
                check(
                    Comparison::Contains(DbValue::VecDbValue(vec![1.into(), 42_u64.into()])),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::Contains(DbValue::VecDbValue(vec![1.into(), 99.into()])),
                    &[(haystack, false)],
                );
            }

            #[test]
            fn compare_contains_mismatched_types_should_not_match() {
                check(
                    Comparison::Contains("abc".into()),
                    &[
                        (1.into(), false),
                        (vec![1_u8].into(), false),
                        (vec![1_i64].into(), false),
                    ],
                );
                check(
                    Comparison::Contains(1.into()),
                    &[
                        ("1".into(), false),
                        (vec![1.5].into(), false),
                        (1.into(), false),
                    ],
                );
                check(
                    Comparison::Contains(vec![1_u8].into()),
                    &[(vec![1_u8].into(), false)],
                );
            }

            #[test]
            fn compare_starts_with_should_match_the_prefix() {
                check(
                    Comparison::StartsWith("a".into()),
                    &[
                        ("abc".into(), true),
                        ("bca".into(), false),
                        ("".into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith("".into()),
                    &[("".into(), true), ("a".into(), true)],
                );
                check(
                    Comparison::StartsWith(strings(&["ab", "23"])),
                    &[
                        ("ab23".into(), true),
                        ("ab2".into(), false),
                        ("23ab".into(), false),
                    ],
                );
                check(Comparison::StartsWith(strings(&[])), &[("a".into(), true)]);
                check(
                    Comparison::StartsWith(1.into()),
                    &[
                        (vec![1, 2, 3].into(), true),
                        (vec![2, 1].into(), false),
                        (vec![0_i64; 0].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(vec![2, 3].into()),
                    &[
                        (vec![2, 3].into(), true),
                        (vec![2, 3, 1].into(), true),
                        (vec![1, 2, 3].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(1_u64.into()),
                    &[
                        (vec![1_u64, 2].into(), true),
                        (vec![2_u64, 1].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(vec![2_u64, 3].into()),
                    &[
                        (vec![2_u64, 3, 1].into(), true),
                        (vec![1_u64, 2, 3].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(1.1.into()),
                    &[
                        (vec![1.1, 2.1].into(), true),
                        (vec![2.1, 1.1].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith(vec![2.2, 3.3].into()),
                    &[
                        (vec![2.2, 3.3, 3.3].into(), true),
                        (vec![1.1, 3.3, 2.2].into(), false),
                    ],
                );
                check(
                    Comparison::StartsWith("abc".into()),
                    &[
                        (strings(&["abc", "123"]), true),
                        (strings(&["0", "abc"]), false),
                        (strings(&[]), false),
                    ],
                );
                check(
                    Comparison::StartsWith(strings(&["abc", "123"])),
                    &[
                        (strings(&["abc", "123", "x"]), true),
                        (strings(&["123", "abc"]), false),
                    ],
                );
            }

            #[test]
            fn compare_starts_with_db_value_vector_should_match_the_prefix() {
                let haystack = DbValue::VecDbValue(vec![10.into(), "mid".into(), 20_u64.into()]);

                check(
                    Comparison::StartsWith(10.into()),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::StartsWith("mid".into()),
                    &[(haystack.clone(), false)],
                );
                check(
                    Comparison::StartsWith(DbValue::VecDbValue(vec![10.into(), "mid".into()])),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::StartsWith(DbValue::VecDbValue(vec!["mid".into(), 20_u64.into()])),
                    &[(haystack.clone(), false)],
                );
                check(
                    Comparison::StartsWith(DbValue::VecDbValue(vec![])),
                    &[(haystack, true), (DbValue::VecDbValue(vec![]), true)],
                );
                check(
                    Comparison::StartsWith(10.into()),
                    &[(DbValue::VecDbValue(vec![]), false)],
                );
            }

            #[test]
            fn compare_starts_with_mismatched_types_should_not_match() {
                check(
                    Comparison::StartsWith("abc".into()),
                    &[(1.into(), false), (vec![1_i64].into(), false)],
                );
                check(
                    Comparison::StartsWith(1.into()),
                    &[("1".into(), false), (1.into(), false)],
                );
            }

            #[test]
            fn compare_ends_with_should_match_the_suffix() {
                check(
                    Comparison::EndsWith("a".into()),
                    &[
                        ("bca".into(), true),
                        ("abc".into(), false),
                        ("".into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith("".into()),
                    &[("".into(), true), ("a".into(), true)],
                );
                check(
                    Comparison::EndsWith(strings(&["ab", "23"])),
                    &[("ffeeggab23".into(), true), ("ab23ff".into(), false)],
                );
                check(Comparison::EndsWith(strings(&[])), &[("a".into(), true)]);
                check(
                    Comparison::EndsWith(1.into()),
                    &[
                        (vec![1, 2, 1].into(), true),
                        (vec![1, 1, 3].into(), false),
                        (vec![0_i64; 0].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(vec![2, 3].into()),
                    &[
                        (vec![4, 5, 2, 3].into(), true),
                        (vec![1, 2, 3, 4].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(1_u64.into()),
                    &[
                        (vec![2_u64, 1].into(), true),
                        (vec![1_u64, 2].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(vec![2_u64, 3].into()),
                    &[
                        (vec![1_u64, 2, 3].into(), true),
                        (vec![2_u64, 3, 1].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(1.1.into()),
                    &[
                        (vec![2.1, 1.1].into(), true),
                        (vec![1.1, 4.4].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith(vec![2.2, 3.3].into()),
                    &[
                        (vec![3.3, 4.4, 2.2, 3.3].into(), true),
                        (vec![1.1, 3.3, 2.2].into(), false),
                    ],
                );
                check(
                    Comparison::EndsWith("abc".into()),
                    &[
                        (strings(&["123", "abc"]), true),
                        (strings(&["0", "abcdef"]), false),
                        (strings(&[]), false),
                    ],
                );
                check(
                    Comparison::EndsWith(strings(&["abc", "123"])),
                    &[
                        (strings(&["x", "abc", "123"]), true),
                        (strings(&["123", "abc"]), false),
                    ],
                );
            }

            #[test]
            fn compare_ends_with_db_value_vector_should_match_the_suffix() {
                let haystack = DbValue::VecDbValue(vec![10.into(), "mid".into(), 20_u64.into()]);

                check(
                    Comparison::EndsWith(20_u64.into()),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::EndsWith(10.into()),
                    &[(haystack.clone(), false)],
                );
                check(
                    Comparison::EndsWith(DbValue::VecDbValue(vec!["mid".into(), 20_u64.into()])),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::EndsWith(DbValue::VecDbValue(vec![10.into(), "mid".into()])),
                    &[(haystack.clone(), false)],
                );
                check(
                    Comparison::EndsWith(DbValue::VecDbValue(vec![])),
                    &[(haystack, true)],
                );
                check(
                    Comparison::EndsWith(10.into()),
                    &[(DbValue::VecDbValue(vec![]), false)],
                );
            }

            #[test]
            fn compare_ends_with_mismatched_types_should_not_match() {
                check(
                    Comparison::EndsWith("abc".into()),
                    &[(1.into(), false), (vec![1_i64].into(), false)],
                );
                check(
                    Comparison::EndsWith(1.into()),
                    &[("1".into(), false), (1.into(), false)],
                );
            }

            #[test]
            fn compare_any_string_should_match_any_substring() {
                check(
                    Comparison::Any("abc".into()),
                    &[("0abc123".into(), true), ("0bc123".into(), false)],
                );
                check(
                    Comparison::Any(strings(&["ab", "99"])),
                    &[("0abc123".into(), true), ("xyz".into(), false)],
                );
                check(
                    Comparison::Any(strings(&["Hello", "Something"])),
                    &[
                        ("Hello World".into(), true),
                        ("Goodbye World".into(), false),
                    ],
                );
                check(
                    Comparison::Any(strings(&[])),
                    &[("abc".into(), false), ("".into(), false)],
                );
            }

            #[test]
            fn compare_any_vectors_should_match_any_element() {
                check(
                    Comparison::Any(1.into()),
                    &[(vec![2, 1, 3].into(), true), (vec![2, 3].into(), false)],
                );
                check(
                    Comparison::Any(vec![99, 3].into()),
                    &[(vec![2, 3].into(), true), (vec![4, 5].into(), false)],
                );
                check(
                    Comparison::Any(1_u64.into()),
                    &[
                        (vec![2_u64, 1].into(), true),
                        (vec![2_u64, 3].into(), false),
                    ],
                );
                check(
                    Comparison::Any(vec![99_u64, 3].into()),
                    &[
                        (vec![2_u64, 3].into(), true),
                        (vec![4_u64, 5].into(), false),
                    ],
                );
                check(
                    Comparison::Any(1.1.into()),
                    &[
                        (vec![2.1, 1.1].into(), true),
                        (vec![2.1, 3.3].into(), false),
                    ],
                );
                check(
                    Comparison::Any(vec![99.9, 3.3].into()),
                    &[
                        (vec![2.2, 3.3].into(), true),
                        (vec![4.4, 5.5].into(), false),
                    ],
                );
                check(
                    Comparison::Any("abc".into()),
                    &[
                        (strings(&["abc", "123"]), true),
                        (strings(&["0", "123"]), false),
                    ],
                );
                check(
                    Comparison::Any(strings(&["abc", "999"])),
                    &[(strings(&["abc", "123"]), true), (strings(&["xyz"]), false)],
                );
            }

            #[test]
            fn compare_any_scalar_in_vector_should_use_in_semantics() {
                check(
                    Comparison::Any(vec![2, 5, 7].into()),
                    &[(5.into(), true), (3.into(), false)],
                );
                check(
                    Comparison::Any(vec![2_u64, 5, 7].into()),
                    &[(5_u64.into(), true), (3_u64.into(), false)],
                );
                check(
                    Comparison::Any(vec![2.0, 5.5, 7.7].into()),
                    &[(5.5.into(), true), (3.3.into(), false)],
                );
            }

            #[test]
            fn compare_any_empty_right_side_should_not_match() {
                check(
                    Comparison::Any(vec![0_i64; 0].into()),
                    &[
                        (vec![1].into(), false),
                        (5.into(), false),
                        (vec![0_i64; 0].into(), false),
                    ],
                );
                check(
                    Comparison::Any(DbValue::VecDbValue(vec![])),
                    &[(DbValue::VecDbValue(vec![1.into()]), false)],
                );
            }

            #[test]
            fn compare_any_db_value_vector_should_match_heterogeneous_elements() {
                let haystack = DbValue::VecDbValue(vec![1.into(), "hello".into(), 42_u64.into()]);

                check(Comparison::Any(1.into()), &[(haystack.clone(), true)]);
                check(Comparison::Any("hello".into()), &[(haystack.clone(), true)]);
                check(Comparison::Any(99.into()), &[(haystack.clone(), false)]);
                check(
                    Comparison::Any(DbValue::VecDbValue(vec![99.into(), 42_u64.into()])),
                    &[(haystack.clone(), true)],
                );
                check(
                    Comparison::Any(DbValue::VecDbValue(vec![99.into(), 100.into()])),
                    &[(haystack, false)],
                );
            }

            #[test]
            fn compare_any_mismatched_types_should_not_match() {
                check(
                    Comparison::Any("abc".into()),
                    &[(1.into(), false), (vec![1_i64].into(), false)],
                );
                check(
                    Comparison::Any(1.into()),
                    &[("1".into(), false), (1.into(), false)],
                );
            }

            #[cfg(not(feature = "regex"))]
            #[test]
            fn compare_regex_without_the_feature_should_not_match() {
                check(
                    Comparison::Regex("a".into()),
                    &[("a".into(), false), (strings(&["a"]), false)],
                );
            }

            #[cfg(feature = "regex")]
            #[test]
            fn compare_regex_should_match_strings_and_string_vectors() {
                check(
                    Comparison::Regex("^a.c$".into()),
                    &[
                        ("abc".into(), true),
                        ("abcd".into(), false),
                        ("".into(), false),
                        (strings(&["x", "adc"]), true),
                        (strings(&["x", "y"]), false),
                        (strings(&[]), false),
                    ],
                );
                check(
                    Comparison::Regex("".into()),
                    &[("anything".into(), true), ("".into(), true)],
                );
                check(Comparison::Regex("(?i)ABC".into()), &[("abc".into(), true)]);
                check(
                    Comparison::Regex("\\d+".into()),
                    &[("é9".into(), true), ("é".into(), false)],
                );
            }

            #[cfg(feature = "regex")]
            #[test]
            fn compare_regex_invalid_or_mismatched_should_not_match() {
                check(
                    Comparison::Regex("(".into()),
                    &[("(".into(), false), (strings(&["("]), false)],
                );
                check(
                    Comparison::Regex(1.into()),
                    &[("1".into(), false), (1.into(), false)],
                );
                check(Comparison::Regex(strings(&["a"])), &[("a".into(), false)]);
                check(
                    Comparison::Regex("a".into()),
                    &[
                        (1.into(), false),
                        (vec![1_i64].into(), false),
                        (DbValue::None, false),
                    ],
                );
            }
        }
    }

    mod equal_variants {
        use super::*;

        #[test]
        fn equal_variants_of_integers_should_be_the_other_integer_and_float_types() {
            assert_eq!(
                equal_variants(&5.into()),
                vec![DbValue::U64(5), DbValue::F64(5.0.into())]
            );
            assert_eq!(
                equal_variants(&(-5).into()),
                vec![DbValue::F64((-5.0).into())]
            );
            assert_eq!(
                equal_variants(&5_u64.into()),
                vec![DbValue::I64(5), DbValue::F64(5.0.into())]
            );
            assert_eq!(equal_variants(&u64::MAX.into()), Vec::<DbValue>::new());
            assert_eq!(
                equal_variants(&((1_i64 << 53) + 1).into()),
                vec![DbValue::U64((1 << 53) + 1)]
            );
        }

        #[test]
        fn equal_variants_of_floats_should_be_the_exact_integers() {
            assert_eq!(
                equal_variants(&5.0.into()),
                vec![DbValue::I64(5), DbValue::U64(5)]
            );
            assert_eq!(equal_variants(&(-5.0).into()), vec![DbValue::I64(-5)]);
            assert_eq!(
                equal_variants(&0.0.into()),
                vec![DbValue::I64(0), DbValue::U64(0)]
            );
            assert!(equal_variants(&(-0.0).into()).is_empty());
            assert!(equal_variants(&5.5.into()).is_empty());
            assert!(equal_variants(&f64::NAN.into()).is_empty());
            assert!(equal_variants(&f64::INFINITY.into()).is_empty());
            assert!(equal_variants(&1e300.into()).is_empty());
            assert!(equal_variants(&(((1_u64 << 53) + 2) as f64).into()).is_empty());
            assert_eq!(
                equal_variants(&((1_u64 << 53) as f64).into()),
                vec![DbValue::I64(1 << 53), DbValue::U64(1 << 53)]
            );
        }

        #[test]
        fn equal_variants_of_vectors_should_be_the_convertible_vectors() {
            assert_eq!(
                equal_variants(&vec![1_i64, 2].into()),
                vec![DbValue::VecU64(vec![1, 2]), vec![1.0, 2.0].into()]
            );
            assert_eq!(
                equal_variants(&vec![-1_i64].into()),
                vec![vec![-1.0].into()]
            );
            assert_eq!(
                equal_variants(&vec![1_u64].into()),
                vec![DbValue::VecI64(vec![1]), vec![1.0].into()]
            );
            assert!(equal_variants(&vec![u64::MAX].into()).is_empty());
            assert_eq!(
                equal_variants(&vec![1.0, 2.0].into()),
                vec![DbValue::VecI64(vec![1, 2]), DbValue::VecU64(vec![1, 2])]
            );
            assert_eq!(
                equal_variants(&vec![-1.0].into()),
                vec![DbValue::VecI64(vec![-1])]
            );
            assert!(equal_variants(&vec![1.5].into()).is_empty());
        }

        #[test]
        fn equal_variants_of_other_types_should_be_empty() {
            for value in [
                DbValue::None,
                "1".into(),
                vec![1_u8].into(),
                strings(&["1"]),
                DbValue::VecDbValue(vec![1.into()]),
            ] {
                assert!(equal_variants(&value).is_empty(), "{value:?}");
            }
        }
    }

    mod key_value_comparison {
        use super::*;

        fn comparison() -> KeyValueComparison {
            KeyValueComparison {
                key: "k".into(),
                value: Comparison::Equal(1.into()),
            }
        }

        #[test]
        fn key_value_comparison_should_clone_compare_and_debug_print() {
            derives(
                comparison(),
                KeyValueComparison {
                    key: "k".into(),
                    value: Comparison::Equal(2.into()),
                },
            );
            assert_ne!(
                comparison(),
                KeyValueComparison {
                    key: "other".into(),
                    value: Comparison::Equal(1.into()),
                }
            );
        }

        #[test]
        fn key_value_comparison_should_round_trip_through_agdb_serialize() {
            agdb_round_trip(&comparison());
        }

        #[cfg(feature = "serde")]
        #[test]
        fn key_value_comparison_should_round_trip_through_serde() {
            serde_round_trip(&comparison());
        }
    }

    #[cfg(feature = "regex")]
    mod regex_is_match {
        use super::*;

        #[test]
        fn regex_is_match_should_match_with_cached_patterns() {
            assert!(regex_is_match("a+", "caat"));
            assert!(regex_is_match("a+", "a"));
            assert!(!regex_is_match("a+", "b"));
        }

        #[test]
        fn regex_is_match_should_move_a_reused_pattern_to_the_tail() {
            assert!(regex_is_match("^a", "a"));
            assert!(regex_is_match("^b", "b"));
            assert!(regex_is_match("^c", "c"));
            assert!(regex_is_match("^a", "a"));
            assert!(regex_is_match("^c", "c"));
            assert!(!regex_is_match("^b", "a"));
        }

        #[test]
        fn regex_is_match_invalid_pattern_should_not_match_and_not_be_cached() {
            assert!(!regex_is_match("(", "("));
            assert!(!regex_is_match("(", "("));
            assert!(regex_is_match("\\(", "("));
        }

        #[test]
        fn regex_is_match_past_the_cache_capacity_should_evict_the_oldest() {
            for i in 0..200 {
                let pattern = format!("^x{i}$");

                assert!(regex_is_match(&pattern, &format!("x{i}")), "{pattern}");
                assert!(!regex_is_match(&pattern, "y"), "{pattern}");
            }

            for i in [0, 100, 199, 0] {
                assert!(regex_is_match(&format!("^x{i}$"), &format!("x{i}")), "{i}");
            }
        }
    }
}
