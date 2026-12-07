use crate::DbError;
use crate::DbErrorType;
use std::net::IpAddr;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

const NANOS_PER_SEC: u32 = 1_000_000_000;
const SYSTEM_TIME_SIZE: usize = 13;

/// Platform agnostic binary serialization. Implement `serialized_size` and
/// either `serialize_into` and `deserialize_from` or `serialize` and
/// `deserialize`, the other pair is provided by the defaults that call it.
/// Implementing none of the pair recurses without end.
pub trait Serialize: Sized {
    /// Serialized bytes of the value.
    fn serialize(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.serialized_size() as usize);
        self.serialize_into(&mut bytes);
        bytes
    }

    /// Appends the serialized bytes of the value to `bytes`.
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.serialize());
    }

    /// Value deserialized from the beginning of `bytes`, trailing bytes are ignored.
    fn deserialize(bytes: &[u8]) -> Result<Self, DbError> {
        Ok(Self::deserialize_from(bytes)?.0)
    }

    /// Value deserialized from the beginning of `bytes` and the number of
    /// bytes it occupied.
    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let value = Self::deserialize(bytes)?;
        let size = value.serialized_size() as usize;
        Ok((value, size))
    }

    /// Number of bytes `serialize` produces.
    fn serialized_size(&self) -> u64;
}

pub trait SerializeStatic: Serialize {
    fn serialized_size_static() -> u64 {
        std::mem::size_of::<Self>() as u64
    }
}

#[inline]
pub(crate) fn u64_at(bytes: &[u8], word: usize) -> u64 {
    let mut le = [0_u8; 8];
    le.copy_from_slice(&bytes[word * 8..(word + 1) * 8]);
    u64::from_le_bytes(le)
}

fn word(bytes: &[u8], ty: &str) -> Result<[u8; 8], DbError> {
    bytes
        .get(0..8)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| {
            DbError::serialization(
                DbErrorType::OutOfBounds,
                format!("{ty} deserialization error"),
            )
        })
}

fn length_prefixed<'a>(bytes: &'a [u8], ty: &str) -> Result<(&'a [u8], usize), DbError> {
    let (len, begin) = usize::deserialize_from(bytes)?;

    begin
        .checked_add(len)
        .and_then(|end| Some((bytes.get(begin..end)?, end)))
        .ok_or_else(|| {
            DbError::serialization(
                DbErrorType::OutOfBounds,
                format!("{ty} deserialization error"),
            )
        })
}

impl SerializeStatic for i64 {}
impl SerializeStatic for u64 {}
impl SerializeStatic for f64 {}

impl Serialize for i64 {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.to_le_bytes());
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        Ok((Self::from_le_bytes(word(bytes, "i64")?), 8))
    }

    fn serialized_size(&self) -> u64 {
        Self::serialized_size_static()
    }
}

impl Serialize for u64 {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.to_le_bytes());
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        Ok((Self::from_le_bytes(word(bytes, "u64")?), 8))
    }

    fn serialized_size(&self) -> u64 {
        Self::serialized_size_static()
    }
}

impl Serialize for f64 {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.to_le_bytes());
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        Ok((Self::from_le_bytes(word(bytes, "f64")?), 8))
    }

    fn serialized_size(&self) -> u64 {
        Self::serialized_size_static()
    }
}

impl Serialize for usize {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        (*self as u64).serialize_into(bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (value, size) = u64::deserialize_from(bytes)?;
        usize::try_from(value)
            .map(|value| (value, size))
            .map_err(DbError::from)
    }

    fn serialized_size(&self) -> u64 {
        u64::serialized_size_static()
    }
}

impl Serialize for String {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.len().serialize_into(bytes);
        bytes.extend_from_slice(self.as_bytes());
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (content, size) = length_prefixed(bytes, "String")?;
        Ok((String::from_utf8(content.to_vec())?, size))
    }

    fn serialized_size(&self) -> u64 {
        self.len().serialized_size() + self.len() as u64
    }
}

impl Serialize for bool {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        bytes.push(*self as u8);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        bytes
            .first()
            .ok_or_else(|| {
                DbError::serialization(DbErrorType::OutOfBounds, "bool deserialization error")
            })
            .map(|&b| (b != 0, 1))
    }

    fn serialized_size(&self) -> u64 {
        1
    }
}

impl<T: Serialize> Serialize for Vec<T> {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.len().serialize_into(bytes);

        for value in self {
            value.serialize_into(bytes);
        }
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (len, mut begin) = usize::deserialize_from(bytes)?;
        // A corrupted length must not reserve more memory than the input
        // itself occupies. Valid vectors still grow past this as they decode.
        let mut vec = Self::with_capacity(len.min(bytes.len() / size_of::<T>().max(1)));

        for _ in 0..len {
            let (value, size) = T::deserialize_from(&bytes[begin..]).map_err(|_| {
                DbError::serialization(
                    DbErrorType::OutOfBounds,
                    format!("Vec<{}> deserialization error", std::any::type_name::<T>()),
                )
            })?;
            begin += size;
            vec.push(value);
        }

        Ok((vec, begin))
    }

    fn serialized_size(&self) -> u64 {
        let mut len = self.len().serialized_size();

        for value in self {
            len += value.serialized_size();
        }

        len
    }
}

impl Serialize for Vec<u8> {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.len().serialize_into(bytes);
        bytes.extend_from_slice(self);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (content, size) = length_prefixed(bytes, "Vec<u8>")?;
        Ok((content.to_vec(), size))
    }

    fn serialized_size(&self) -> u64 {
        self.len().serialized_size() + self.len() as u64
    }
}

impl<T: Serialize> Serialize for Option<T> {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        match self {
            Some(value) => {
                bytes.push(1);
                value.serialize_into(bytes);
            }
            None => bytes.push(0),
        }
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        match bytes.first() {
            Some(0) => Ok((None, 1)),
            Some(1) => {
                let (value, size) = T::deserialize_from(&bytes[1..])?;
                Ok((Some(value), 1 + size))
            }
            _ => Err(DbError::serialization(
                DbErrorType::OutOfBounds,
                "Option deserialization error",
            )),
        }
    }

    fn serialized_size(&self) -> u64 {
        1 + self.as_ref().map_or(0, Serialize::serialized_size)
    }
}

impl<A: Serialize, B: Serialize> Serialize for (A, B) {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.0.serialize_into(bytes);
        self.1.serialize_into(bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (a, a_size) = A::deserialize_from(bytes)?;
        let (b, b_size) = B::deserialize_from(&bytes[a_size..])?;

        Ok(((a, b), a_size + b_size))
    }

    fn serialized_size(&self) -> u64 {
        self.0.serialized_size() + self.1.serialized_size()
    }
}

impl Serialize for PathBuf {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.to_string_lossy().to_string().serialize_into(bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (s, size) = String::deserialize_from(bytes)?;
        Ok((PathBuf::from(s), size))
    }

    fn serialized_size(&self) -> u64 {
        self.to_string_lossy().to_string().serialized_size()
    }
}

impl Serialize for SystemTime {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        let (duration, before_epoch) = match self.duration_since(UNIX_EPOCH) {
            Ok(duration) => (duration, false),
            Err(duration) => (duration.duration(), true),
        };
        let secs = duration.as_secs();
        let nanos = duration.subsec_nanos();
        bytes.extend_from_slice(&secs.to_le_bytes());
        bytes.extend_from_slice(&nanos.to_le_bytes());
        bytes.push(if before_epoch { 0_u8 } else { 1_u8 });
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        if bytes.len() < SYSTEM_TIME_SIZE {
            return Err(DbError::serialization(
                DbErrorType::NotEnoughData,
                format!(
                    "SystemTime deserialization error: got {} bytes, expected at least 13 bytes",
                    bytes.len()
                ),
            ));
        }
        let mut secs_bytes = [0_u8; 8];
        secs_bytes.copy_from_slice(&bytes[0..8]);
        let mut nanos_bytes = [0_u8; 4];
        nanos_bytes.copy_from_slice(&bytes[8..12]);
        let before_epoch = bytes[12] == 0_u8;
        let secs = u64::from_le_bytes(secs_bytes);
        let nanos = u32::from_le_bytes(nanos_bytes);
        let secs = secs
            .checked_add(u64::from(nanos / NANOS_PER_SEC))
            .ok_or_else(|| {
                DbError::serialization(
                    DbErrorType::OutOfBounds,
                    "SystemTime deserialization error: seconds overflow",
                )
            })?;
        let duration = Duration::new(secs, nanos % NANOS_PER_SEC);

        let time = if before_epoch {
            UNIX_EPOCH.checked_sub(duration).ok_or_else(|| {
                DbError::serialization(
                    DbErrorType::OutOfBounds,
                    "SystemTime before UNIX_EPOCH is too far in the past",
                )
            })?
        } else {
            UNIX_EPOCH.checked_add(duration).ok_or_else(|| {
                DbError::serialization(
                    DbErrorType::OutOfBounds,
                    "SystemTime after UNIX_EPOCH is too far in the future",
                )
            })?
        };

        Ok((time, SYSTEM_TIME_SIZE))
    }

    fn serialized_size(&self) -> u64 {
        SYSTEM_TIME_SIZE as u64
    }
}

impl Serialize for SocketAddr {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.to_string().serialize_into(bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (s, size) = String::deserialize_from(bytes)?;
        let value = s.parse().map_err(|e| {
            DbError::serialization(
                DbErrorType::TypeError,
                format!("Cannot convert string to SocketAddr: {e}"),
            )
        })?;
        Ok((value, size))
    }

    fn serialized_size(&self) -> u64 {
        self.to_string().serialized_size()
    }
}

impl Serialize for IpAddr {
    fn serialize_into(&self, bytes: &mut Vec<u8>) {
        self.to_string().serialize_into(bytes);
    }

    fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
        let (s, size) = String::deserialize_from(bytes)?;
        let value = s.parse().map_err(|e| {
            DbError::serialization(
                DbErrorType::TypeError,
                format!("Cannot convert string to IpAddr: {e}"),
            )
        })?;
        Ok((value, size))
    }

    fn serialized_size(&self) -> u64 {
        self.to_string().serialized_size()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    const NANOS: u32 = 1_000_000_000;

    fn round_trip<T: Serialize + PartialEq + Debug>(value: T) {
        let mut bytes = value.serialize();
        let len = bytes.len();

        assert_eq!(len as u64, value.serialized_size(), "{value:?}");
        assert_eq!(T::deserialize(&bytes).unwrap(), value);

        let mut appended = vec![0xEF];
        value.serialize_into(&mut appended);
        assert_eq!(appended[1..], bytes[..], "serialize_into");

        bytes.extend([0xAB, 0xCD]);
        assert_eq!(
            T::deserialize(&bytes).unwrap(),
            value,
            "with trailing bytes"
        );
        assert_eq!(
            T::deserialize_from(&bytes).unwrap(),
            (value, len),
            "deserialize_from"
        );
    }

    #[derive(Debug, PartialEq)]
    struct Legacy(u64);

    impl Serialize for Legacy {
        fn serialize(&self) -> Vec<u8> {
            self.0.serialize()
        }

        fn deserialize(bytes: &[u8]) -> Result<Self, DbError> {
            Ok(Self(u64::deserialize(bytes)?))
        }

        fn serialized_size(&self) -> u64 {
            self.0.serialized_size()
        }
    }

    #[derive(Debug, PartialEq)]
    struct Appending(u64);

    impl Serialize for Appending {
        fn serialize_into(&self, bytes: &mut Vec<u8>) {
            self.0.serialize_into(bytes);
        }

        fn deserialize_from(bytes: &[u8]) -> Result<(Self, usize), DbError> {
            let (value, size) = u64::deserialize_from(bytes)?;
            Ok((Self(value), size))
        }

        fn serialized_size(&self) -> u64 {
            self.0.serialized_size()
        }
    }

    fn assert_prefixes_fail<T: Serialize + Debug>(value: &T) {
        let bytes = value.serialize();

        for len in 0..bytes.len() {
            assert!(
                T::deserialize(&bytes[..len]).is_err(),
                "{value:?} deserialized from {len} of {} bytes",
                bytes.len()
            );
        }
    }

    fn out_of_bounds(description: &str) -> DbError {
        DbError::serialization(DbErrorType::OutOfBounds, description)
    }

    fn vec_error<T>() -> DbError {
        out_of_bounds(&format!(
            "Vec<{}> deserialization error",
            std::any::type_name::<T>()
        ))
    }

    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn random_bytes(state: &mut u64, len: usize) -> Vec<u8> {
        (0..len).map(|_| xorshift(state) as u8).collect()
    }

    fn survive<T: Serialize>(bytes: &[u8]) {
        if let Ok(value) = T::deserialize(bytes) {
            let _ = value.serialize();
            let _ = value.serialized_size();
        }
    }

    fn survive_all(bytes: &[u8]) {
        survive::<i64>(bytes);
        survive::<u64>(bytes);
        survive::<f64>(bytes);
        survive::<usize>(bytes);
        survive::<bool>(bytes);
        survive::<String>(bytes);
        survive::<Vec<u8>>(bytes);
        survive::<Vec<u64>>(bytes);
        survive::<Vec<String>>(bytes);
        survive::<Vec<Vec<u8>>>(bytes);
        survive::<Vec<bool>>(bytes);
        survive::<Option<u64>>(bytes);
        survive::<Option<String>>(bytes);
        survive::<(String, u64)>(bytes);
        survive::<(Vec<u8>, Option<String>)>(bytes);
        survive::<PathBuf>(bytes);
        survive::<SystemTime>(bytes);
        survive::<SocketAddr>(bytes);
        survive::<IpAddr>(bytes);
    }

    fn time(secs: u64, nanos: u32, after_epoch: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(secs.to_le_bytes());
        bytes.extend(nanos.to_le_bytes());
        bytes.push(after_epoch as u8);
        bytes
    }

    fn string_bytes(len: u64, content: &[u8]) -> Vec<u8> {
        let mut bytes = len.serialize();
        bytes.extend(content);
        bytes
    }

    mod serialize {
        use super::*;

        #[allow(clippy::module_inception)]
        mod serialize {
            use super::*;

            #[test]
            fn serialize_appending_implementation_should_use_serialize_into() {
                assert_eq!(Appending(5).serialize(), 5_u64.serialize());
            }

            #[test]
            fn serialize_i64_should_be_little_endian() {
                assert_eq!(1_i64.serialize(), vec![1, 0, 0, 0, 0, 0, 0, 0]);
                assert_eq!(
                    (-2_i64).serialize(),
                    vec![0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
                );
                assert_eq!(i64::MIN.serialize(), vec![0, 0, 0, 0, 0, 0, 0, 0x80]);
            }

            #[test]
            fn serialize_i64_should_round_trip_boundaries() {
                for value in [
                    0,
                    1,
                    -1,
                    i64::MIN,
                    i64::MAX,
                    i64::MIN + 1,
                    i64::MAX - 1,
                    256,
                    -256,
                ] {
                    round_trip(value);
                }
            }

            #[test]
            fn serialize_u64_should_be_little_endian() {
                assert_eq!(258_u64.serialize(), vec![2, 1, 0, 0, 0, 0, 0, 0]);
                assert_eq!(u64::MAX.serialize(), vec![0xFF; 8]);
            }

            #[test]
            fn serialize_u64_should_round_trip_boundaries() {
                for value in [
                    0,
                    1,
                    u64::MAX,
                    u64::MAX - 1,
                    u32::MAX as u64,
                    u32::MAX as u64 + 1,
                ] {
                    round_trip(value);
                }
            }

            #[test]
            fn serialize_f64_should_round_trip_values() {
                for value in [
                    0.0,
                    1.5,
                    -std::f64::consts::PI,
                    f64::MIN,
                    f64::MAX,
                    f64::MIN_POSITIVE,
                    f64::EPSILON,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    5e-324,
                ] {
                    round_trip(value);
                }
            }

            #[test]
            fn serialize_f64_should_keep_bits_of_nan_and_negative_zero() {
                for value in [
                    f64::NAN,
                    -f64::NAN,
                    -0.0,
                    f64::from_bits(0x7ff0_0000_0000_0001),
                    f64::from_bits(0x7fff_ffff_ffff_ffff),
                ] {
                    let restored = f64::deserialize(&value.serialize()).unwrap();

                    assert_eq!(restored.to_bits(), value.to_bits());
                }
            }

            #[test]
            fn serialize_usize_should_match_u64() {
                for value in [0_usize, 1, 10, usize::MAX] {
                    assert_eq!(value.serialize(), (value as u64).serialize());
                    round_trip(value);
                }
            }

            #[test]
            fn serialize_bool_should_be_one_byte() {
                assert_eq!(true.serialize(), vec![1]);
                assert_eq!(false.serialize(), vec![0]);
                round_trip(true);
                round_trip(false);
            }

            #[test]
            fn serialize_string_should_prefix_length() {
                assert_eq!("".to_string().serialize(), vec![0; 8]);
                assert_eq!(
                    "ab".to_string().serialize(),
                    string_bytes(2, "ab".as_bytes())
                );
            }

            #[test]
            fn serialize_string_should_round_trip_special_contents() {
                for text in [
                    "",
                    "a",
                    "This string has 24 bytes",
                    "žluťoučký kůň",
                    "日本語",
                    "emoji \u{1F600}",
                    "with\0nul",
                    "\n\r\t",
                    "C:\\windows\\path",
                    "\u{10FFFF}",
                ] {
                    round_trip(text.to_string());
                }
            }

            #[test]
            fn serialize_string_should_round_trip_large_value() {
                round_trip("x".repeat(1 << 20));
            }

            #[test]
            fn serialize_bytes_should_prefix_length() {
                assert_eq!(Vec::<u8>::new().serialize(), vec![0; 8]);
                assert_eq!(vec![9_u8, 8].serialize(), string_bytes(2, &[9, 8]));
            }

            #[test]
            fn serialize_bytes_should_round_trip_values() {
                round_trip(Vec::<u8>::new());
                round_trip(vec![0_u8]);
                round_trip(vec![1_u8, 2_u8, 3_u8]);
                round_trip((0..=255_u8).collect::<Vec<u8>>());
                round_trip(vec![0xFF_u8; 1 << 20]);
            }

            #[test]
            fn serialize_vec_should_prefix_count_and_concatenate_elements() {
                let mut expected = 2_u64.serialize();
                expected.extend(1_u64.serialize());
                expected.extend(2_u64.serialize());

                assert_eq!(vec![1_u64, 2].serialize(), expected);
                assert_eq!(Vec::<u64>::new().serialize(), vec![0; 8]);
            }

            #[test]
            fn serialize_vec_should_round_trip_element_types() {
                round_trip(Vec::<u64>::new());
                round_trip(vec![1_u64, 2_u64, 3_u64]);
                round_trip(vec![i64::MIN, 0, i64::MAX]);
                round_trip(vec![0.5_f64, -1.5]);
                round_trip(vec![true, false, true]);
                round_trip(vec![
                    "Hello".to_string(),
                    String::new(),
                    "World".to_string(),
                ]);
                round_trip(vec![vec![1_u8], vec![], vec![2, 3]]);
                round_trip(vec![Some(1_u64), None, Some(3)]);
                round_trip(vec![("a".to_string(), 1_u64), (String::new(), 2)]);
                round_trip(vec![vec![vec![1_u64, 2], vec![]], vec![]]);
            }

            #[test]
            fn serialize_vec_should_round_trip_many_elements() {
                round_trip((0..100_000_u64).collect::<Vec<u64>>());
                round_trip(
                    (0..10_000)
                        .map(|i| format!("item {i}"))
                        .collect::<Vec<String>>(),
                );
            }

            #[test]
            fn serialize_option_should_use_tag_byte() {
                assert_eq!(None::<u64>.serialize(), vec![0]);
                assert_eq!(
                    Some(5_u64).serialize(),
                    [vec![1], 5_u64.serialize()].concat()
                );
            }

            #[test]
            fn serialize_option_should_round_trip_values() {
                round_trip(None::<u64>);
                round_trip(Some(7_u64));
                round_trip(Some(String::new()));
                round_trip(Some(Some(1_u64)));
                round_trip(Some(None::<u64>));
                round_trip(None::<Option<u64>>);
                round_trip(Some(vec![1_u8]));
            }

            #[test]
            fn serialize_tuple_should_concatenate_both_values() {
                assert_eq!(
                    ("a".to_string(), 5_u64).serialize(),
                    [string_bytes(1, "a".as_bytes()), 5_u64.serialize()].concat()
                );
            }

            #[test]
            fn serialize_tuple_should_round_trip_values() {
                round_trip(("owner".to_string(), 5_u64));
                round_trip((String::new(), String::new()));
                round_trip((1_u64, 2_u64));
                round_trip((vec![1_u8], Some(true)));
                round_trip((("a".to_string(), 1_u64), vec![2_u64]));
            }

            #[test]
            fn serialize_path_buf_should_round_trip_values() {
                for path in [
                    "",
                    "/some/test/path",
                    "relative/path",
                    "C:\\Users\\name\\file.txt",
                    "\\\\server\\share\\file",
                    "./a/../b",
                    "dir with spaces/žluťoučký",
                ] {
                    round_trip(PathBuf::from(path));
                }
            }

            #[test]
            fn serialize_path_buf_should_serialize_as_string() {
                assert_eq!(
                    PathBuf::from("a/b").serialize(),
                    PathBuf::from("a/b")
                        .to_string_lossy()
                        .to_string()
                        .serialize()
                );
            }

            #[cfg(unix)]
            #[test]
            fn serialize_path_buf_non_utf8_should_be_lossy() {
                use std::ffi::OsString;
                use std::os::unix::ffi::OsStringExt;
                let path = PathBuf::from(OsString::from_vec(
                    "a".bytes().chain([0xFF]).chain("b".bytes()).collect(),
                ));

                let restored = PathBuf::deserialize(&path.serialize()).unwrap();

                assert_eq!(restored, PathBuf::from("a\u{FFFD}b"));
            }

            #[test]
            fn serialize_system_time_should_use_thirteen_byte_layout() {
                let time_value = UNIX_EPOCH + Duration::new(0x0102, 7_000);

                assert_eq!(time_value.serialize(), time(0x0102, 7_000, true));
                assert_eq!(
                    (UNIX_EPOCH - Duration::new(5, 6_000)).serialize(),
                    time(5, 6_000, false)
                );
            }

            #[test]
            fn serialize_system_time_should_round_trip_values() {
                for value in [
                    UNIX_EPOCH,
                    UNIX_EPOCH + Duration::from_secs(1_000_000),
                    UNIX_EPOCH + Duration::new(1, 1_000),
                    UNIX_EPOCH + Duration::new(1, NANOS - 1_000),
                    UNIX_EPOCH - Duration::from_secs(1),
                    UNIX_EPOCH - Duration::new(86_400 * 365 * 100, 999_000),
                    UNIX_EPOCH + Duration::from_secs(86_400 * 365 * 3000),
                    SystemTime::now(),
                ] {
                    round_trip(value);
                }
            }

            #[test]
            fn serialize_system_time_epoch_should_be_after_epoch_zero() {
                assert_eq!(UNIX_EPOCH.serialize(), time(0, 0, true));
            }

            #[test]
            fn serialize_socket_address_should_round_trip_values() {
                for addr in [
                    "127.0.0.1:8080",
                    "0.0.0.0:0",
                    "255.255.255.255:65535",
                    "[::1]:443",
                    "[2001:db8::1]:80",
                    "[::]:1",
                    "[::ffff:1.2.3.4]:5",
                ] {
                    round_trip(addr.parse::<SocketAddr>().unwrap());
                }
            }

            #[test]
            fn serialize_ip_address_should_round_trip_values() {
                for addr in [
                    "127.0.0.1",
                    "0.0.0.0",
                    "255.255.255.255",
                    "::1",
                    "::",
                    "2001:db8::1",
                    "::ffff:1.2.3.4",
                    "fe80::1",
                ] {
                    round_trip(addr.parse::<IpAddr>().unwrap());
                }
            }

            #[test]
            fn serialize_address_should_serialize_as_string() {
                let socket: SocketAddr = "127.0.0.1:8080".parse().unwrap();
                let ip: IpAddr = "::1".parse().unwrap();

                assert_eq!(socket.serialize(), "127.0.0.1:8080".to_string().serialize());
                assert_eq!(ip.serialize(), "::1".to_string().serialize());
            }
        }

        mod deserialize {
            use super::*;

            #[test]
            fn deserialize_appending_implementation_should_drop_the_consumed_size() {
                assert_eq!(
                    Appending::deserialize(&5_u64.serialize()).unwrap(),
                    Appending(5)
                );
            }

            #[test]
            fn deserialize_i64_empty_and_short_should_fail() {
                for len in 0..8 {
                    assert_eq!(
                        i64::deserialize(&vec![0; len]),
                        Err(out_of_bounds("i64 deserialization error"))
                    );
                }
            }

            #[test]
            fn deserialize_i64_should_use_first_eight_bytes() {
                assert_eq!(i64::deserialize(&[1, 0, 0, 0, 0, 0, 0, 0, 9, 9]), Ok(1));
            }

            #[test]
            fn deserialize_u64_empty_and_short_should_fail() {
                for len in 0..8 {
                    assert_eq!(
                        u64::deserialize(&vec![0; len]),
                        Err(out_of_bounds("u64 deserialization error"))
                    );
                }
            }

            #[test]
            fn deserialize_u64_should_use_first_eight_bytes() {
                assert_eq!(u64::deserialize(&[0xFF; 9]), Ok(u64::MAX));
            }

            #[test]
            fn deserialize_f64_empty_and_short_should_fail() {
                for len in 0..8 {
                    assert_eq!(
                        f64::deserialize(&vec![0; len]),
                        Err(out_of_bounds("f64 deserialization error"))
                    );
                }
            }

            #[test]
            fn deserialize_usize_short_should_fail() {
                assert_eq!(
                    usize::deserialize(&[1, 2, 3]),
                    Err(out_of_bounds("u64 deserialization error"))
                );
            }

            #[test]
            fn deserialize_bool_empty_should_fail() {
                assert_eq!(
                    bool::deserialize(&[]),
                    Err(out_of_bounds("bool deserialization error"))
                );
            }

            #[test]
            fn deserialize_bool_should_treat_any_nonzero_byte_as_true() {
                assert_eq!(bool::deserialize(&[0]), Ok(false));

                for byte in 1..=255_u8 {
                    assert_eq!(bool::deserialize(&[byte]), Ok(true));
                }
            }

            #[test]
            fn deserialize_string_truncated_should_fail() {
                let mut bytes = "This string has 24 bytes".to_string().serialize();
                bytes.pop();

                assert_eq!(
                    String::deserialize(&bytes),
                    Err(out_of_bounds("String deserialization error"))
                );
                assert_prefixes_fail(&"This string has 24 bytes".to_string());
            }

            #[test]
            fn deserialize_string_invalid_utf8_should_fail() {
                for content in [
                    &[0xdf, 0xff][..],
                    &[0xff],
                    &[0xc0, 0x80],
                    &[0xed, 0xa0, 0x80],
                ] {
                    let bytes = string_bytes(content.len() as u64, content);

                    let error = String::deserialize(&bytes).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::TypeError);
                }
            }

            #[test]
            fn deserialize_string_huge_length_should_fail_without_overflow() {
                for len in [
                    u64::MAX,
                    u64::MAX - 7,
                    u64::MAX - 8,
                    u64::MAX - 9,
                    1 << 63,
                    (1 << 32) + 1,
                    9,
                ] {
                    assert_eq!(
                        String::deserialize(&string_bytes(len, "abc".as_bytes())),
                        Err(out_of_bounds("String deserialization error")),
                        "len {len}"
                    );
                }
            }

            #[test]
            fn deserialize_string_zero_length_should_be_empty() {
                assert_eq!(
                    String::deserialize(&string_bytes(0, "ignored".as_bytes())),
                    Ok(String::new())
                );
            }

            #[test]
            fn deserialize_bytes_truncated_should_fail() {
                let mut bytes = vec![1_u8, 2_u8, 3_u8].serialize();
                bytes.pop();

                assert_eq!(
                    Vec::<u8>::deserialize(&bytes),
                    Err(out_of_bounds("Vec<u8> deserialization error"))
                );
                assert_prefixes_fail(&vec![1_u8, 2, 3]);
            }

            #[test]
            fn deserialize_bytes_huge_length_should_fail_without_overflow() {
                for len in [u64::MAX, u64::MAX - 7, u64::MAX - 8, 1 << 63, 4] {
                    assert_eq!(
                        Vec::<u8>::deserialize(&string_bytes(len, "abc".as_bytes())),
                        Err(out_of_bounds("Vec<u8> deserialization error")),
                        "len {len}"
                    );
                }
            }

            #[test]
            fn deserialize_vec_truncated_should_fail_with_element_type() {
                let mut bytes = vec![1_u64, 2_u64, 3_u64].serialize();
                bytes.pop();

                assert_eq!(Vec::<u64>::deserialize(&bytes), Err(vec_error::<u64>()));
                assert_prefixes_fail(&vec![1_u64, 2, 3]);
                assert_prefixes_fail(&vec!["Hello".to_string(), "World".to_string()]);
            }

            #[test]
            fn deserialize_vec_with_too_few_elements_should_fail() {
                let bytes = 1_usize.serialize();

                assert_eq!(
                    Vec::<String>::deserialize(&bytes),
                    Err(vec_error::<String>())
                );

                let mut bytes = 3_usize.serialize();
                bytes.extend(1_u64.serialize());
                bytes.extend(2_u64.serialize());

                assert_eq!(Vec::<u64>::deserialize(&bytes), Err(vec_error::<u64>()));
            }

            #[test]
            fn deserialize_vec_huge_count_should_fail_without_preallocating() {
                for len in [usize::MAX, usize::MAX / 2, 1 << 40, 1 << 20] {
                    let bytes = len.serialize();

                    assert_eq!(Vec::<u64>::deserialize(&bytes), Err(vec_error::<u64>()));
                    assert_eq!(
                        Vec::<String>::deserialize(&bytes),
                        Err(vec_error::<String>())
                    );
                    assert_eq!(Vec::<bool>::deserialize(&bytes), Err(vec_error::<bool>()));
                }
            }

            #[test]
            fn deserialize_vec_missing_count_should_fail() {
                assert_eq!(
                    Vec::<u64>::deserialize(&[1, 2, 3]),
                    Err(out_of_bounds("u64 deserialization error"))
                );
                assert!(Vec::<u64>::deserialize(&[]).is_err());
            }

            #[test]
            fn deserialize_option_invalid_should_fail() {
                assert!(Option::<u64>::deserialize(&[]).is_err());
                assert!(Option::<u64>::deserialize(&[1, 0]).is_err());

                for tag in 2..=255_u8 {
                    assert_eq!(
                        Option::<u64>::deserialize(&[tag]),
                        Err(out_of_bounds("Option deserialization error"))
                    );
                }
            }

            #[test]
            fn deserialize_option_none_should_ignore_trailing_bytes() {
                assert_eq!(Option::<u64>::deserialize(&[0, 1, 2, 3]), Ok(None));
            }

            #[test]
            fn deserialize_option_some_should_propagate_value_error() {
                assert_eq!(
                    Option::<String>::deserialize(&[1, 1, 2]),
                    Err(out_of_bounds("u64 deserialization error"))
                );
            }

            #[test]
            fn deserialize_tuple_truncated_should_fail() {
                let mut bytes = ("owner".to_string(), 5_u64).serialize();
                bytes.pop();

                assert!(<(String, u64)>::deserialize(&bytes).is_err());
                assert_prefixes_fail(&("owner".to_string(), 5_u64));
                assert_prefixes_fail(&(1_u64, Some("x".to_string())));
            }

            #[test]
            fn deserialize_tuple_should_report_failing_member() {
                let bytes = string_bytes(1, "a".as_bytes());

                assert_eq!(
                    <(String, u64)>::deserialize(&bytes),
                    Err(out_of_bounds("u64 deserialization error"))
                );
            }

            #[test]
            fn deserialize_path_buf_invalid_should_fail() {
                assert!(PathBuf::deserialize(&[]).is_err());
                assert!(PathBuf::deserialize(&string_bytes(2, &[0xdf, 0xff])).is_err());
                assert_prefixes_fail(&PathBuf::from("/some/test/path"));
            }

            #[test]
            fn deserialize_system_time_short_should_fail_with_not_enough_data() {
                for len in 0..13 {
                    assert_eq!(
                        SystemTime::deserialize(&vec![0; len]),
                        Err(DbError::serialization(
                            DbErrorType::NotEnoughData,
                            format!(
                                "SystemTime deserialization error: got {len} bytes, expected at least 13 bytes"
                            )
                        ))
                    );
                }
            }

            #[test]
            fn deserialize_system_time_should_ignore_trailing_bytes() {
                let mut bytes = time(5, 0, true);
                bytes.extend([9; 10]);

                assert_eq!(
                    SystemTime::deserialize(&bytes),
                    Ok(UNIX_EPOCH + Duration::from_secs(5))
                );
            }

            #[test]
            fn deserialize_system_time_flag_other_than_zero_should_be_after_epoch() {
                for flag in 1..=255_u8 {
                    let mut bytes = time(5, 0, true);
                    bytes[12] = flag;

                    assert_eq!(
                        SystemTime::deserialize(&bytes),
                        Ok(UNIX_EPOCH + Duration::from_secs(5))
                    );
                }
            }

            #[test]
            fn deserialize_system_time_nanos_over_second_should_carry_into_seconds() {
                assert_eq!(
                    SystemTime::deserialize(&time(1, NANOS + 5, true)),
                    Ok(UNIX_EPOCH + Duration::new(2, 5))
                );
                assert_eq!(
                    SystemTime::deserialize(&time(1, u32::MAX, true)),
                    Ok(UNIX_EPOCH
                        + Duration::new(1 + u64::from(u32::MAX / NANOS), u32::MAX % NANOS))
                );
                assert_eq!(
                    SystemTime::deserialize(&time(1, NANOS + 5, false)),
                    Ok(UNIX_EPOCH - Duration::new(2, 5))
                );
            }

            #[test]
            fn deserialize_system_time_seconds_overflow_should_fail_instead_of_panic() {
                assert_eq!(
                    SystemTime::deserialize(&time(u64::MAX, NANOS, true)),
                    Err(out_of_bounds(
                        "SystemTime deserialization error: seconds overflow"
                    ))
                );
                assert!(SystemTime::deserialize(&time(u64::MAX, u32::MAX, false)).is_err());
            }

            #[test]
            fn deserialize_system_time_too_far_after_epoch_should_fail() {
                assert_eq!(
                    SystemTime::deserialize(&time(u64::MAX, 0, true)),
                    Err(out_of_bounds(
                        "SystemTime after UNIX_EPOCH is too far in the future"
                    ))
                );
            }

            #[test]
            fn deserialize_system_time_too_far_before_epoch_should_fail() {
                assert_eq!(
                    SystemTime::deserialize(&time(u64::MAX, 0, false)),
                    Err(out_of_bounds(
                        "SystemTime before UNIX_EPOCH is too far in the past"
                    ))
                );
            }

            #[test]
            fn deserialize_socket_address_invalid_should_fail_with_type_error() {
                for text in [
                    "",
                    "garbage",
                    "127.0.0.1",
                    "127.0.0.1:",
                    "127.0.0.1:65536",
                    "127.0.0.1:-1",
                    "256.0.0.1:80",
                    "::1:80",
                    " 127.0.0.1:80",
                    "127.0.0.1:80 ",
                ] {
                    let error = SocketAddr::deserialize(&text.to_string().serialize()).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::TypeError, "{text:?}");
                    assert!(
                        error
                            .description
                            .starts_with("Cannot convert string to SocketAddr: "),
                        "{text:?}"
                    );
                }
            }

            #[test]
            fn deserialize_socket_address_truncated_should_fail() {
                assert_prefixes_fail(&"127.0.0.1:8080".parse::<SocketAddr>().unwrap());
                assert!(SocketAddr::deserialize(&[]).is_err());
            }

            #[test]
            fn deserialize_ip_address_invalid_should_fail_with_type_error() {
                for text in [
                    "",
                    "garbage",
                    "1.2.3",
                    "1.2.3.4.5",
                    "256.1.1.1",
                    "::g",
                    "1.2.3.4:80",
                    " ::1",
                ] {
                    let error = IpAddr::deserialize(&text.to_string().serialize()).unwrap_err();

                    assert_eq!(error.ty, DbErrorType::TypeError, "{text:?}");
                    assert!(
                        error
                            .description
                            .starts_with("Cannot convert string to IpAddr: "),
                        "{text:?}"
                    );
                }
            }

            #[test]
            fn deserialize_ip_address_truncated_should_fail() {
                assert_prefixes_fail(&"2001:db8::1".parse::<IpAddr>().unwrap());
                assert!(IpAddr::deserialize(&[]).is_err());
            }

            #[test]
            fn deserialize_random_bytes_should_never_panic() {
                let mut state = 0x9E37_79B9_7F4A_7C15_u64;

                for len in 0..80 {
                    for _ in 0..200 {
                        survive_all(&random_bytes(&mut state, len));
                    }
                }
            }

            #[test]
            fn deserialize_mutated_valid_bytes_should_never_panic() {
                let samples: Vec<Vec<u8>> = vec![
                    "hello".to_string().serialize(),
                    vec![1_u8, 2, 3].serialize(),
                    vec![1_u64, 2, 3].serialize(),
                    vec!["a".to_string(), "bc".to_string()].serialize(),
                    Some("x".to_string()).serialize(),
                    ("owner".to_string(), 5_u64).serialize(),
                    (UNIX_EPOCH + Duration::new(7, 8)).serialize(),
                    "127.0.0.1:80".parse::<SocketAddr>().unwrap().serialize(),
                    "::1".parse::<IpAddr>().unwrap().serialize(),
                    vec![vec![1_u8], vec![2, 3]].serialize(),
                ];

                for sample in samples {
                    for pos in 0..sample.len() {
                        for byte in [0x00, 0x01, 0x7F, 0x80, 0xFF] {
                            let mut mutated = sample.clone();
                            mutated[pos] = byte;
                            survive_all(&mutated);
                        }
                    }
                }
            }

            #[test]
            fn deserialize_every_prefix_of_valid_bytes_should_never_panic() {
                let sample = (
                    vec!["a".to_string(), "bc".to_string()],
                    Some(vec![vec![1_u8], vec![2, 3]]),
                )
                    .serialize();

                for len in 0..=sample.len() {
                    survive_all(&sample[..len]);
                }
            }
        }

        mod serialize_into {
            use super::*;

            #[test]
            fn serialize_into_should_append_to_the_bytes() {
                let mut bytes = vec![7_u8];

                "ab".to_string().serialize_into(&mut bytes);
                vec![1_u64].serialize_into(&mut bytes);

                assert_eq!(
                    bytes,
                    [
                        vec![7],
                        string_bytes(2, "ab".as_bytes()),
                        1_u64.serialize(),
                        1_u64.serialize()
                    ]
                    .concat()
                );
            }

            #[test]
            fn serialize_into_legacy_implementation_should_append_its_bytes() {
                let mut bytes = vec![7_u8];

                Legacy(5).serialize_into(&mut bytes);

                assert_eq!(bytes, [vec![7], 5_u64.serialize()].concat());
            }
        }

        mod deserialize_from {
            use super::*;

            #[test]
            fn deserialize_from_should_return_the_consumed_size() {
                let mut bytes = vec!["ab".to_string(), String::new()].serialize();
                bytes.extend([1, 2, 3]);

                assert_eq!(
                    Vec::<String>::deserialize_from(&bytes).unwrap(),
                    (vec!["ab".to_string(), String::new()], 8 + 10 + 8)
                );
            }

            #[test]
            fn deserialize_from_legacy_implementation_should_consume_its_serialized_size() {
                let mut bytes = 5_u64.serialize();
                bytes.push(9);

                assert_eq!(Legacy::deserialize_from(&bytes).unwrap(), (Legacy(5), 8));
            }

            #[test]
            fn deserialize_from_invalid_bytes_should_fail() {
                assert!(Legacy::deserialize_from(&[1]).is_err());
                assert!(Appending::deserialize_from(&[1]).is_err());
            }
        }

        mod serialized_size {
            use super::*;

            #[test]
            fn serialized_size_should_be_fixed_for_fixed_size_types() {
                assert_eq!(0_i64.serialized_size(), 8);
                assert_eq!(0_u64.serialized_size(), 8);
                assert_eq!(0.0_f64.serialized_size(), 8);
                assert_eq!(usize::MAX.serialized_size(), 8);
                assert_eq!(true.serialized_size(), 1);
                assert_eq!(UNIX_EPOCH.serialized_size(), 13);
                assert_eq!((UNIX_EPOCH - Duration::from_secs(1)).serialized_size(), 13);
            }

            #[test]
            fn serialized_size_should_match_serialized_length_of_variable_types() {
                assert_eq!(String::new().serialized_size(), 8);
                assert_eq!("abc".to_string().serialized_size(), 11);
                assert_eq!(Vec::<u8>::new().serialized_size(), 8);
                assert_eq!(vec![1_u8, 2].serialized_size(), 10);
                assert_eq!(Vec::<u64>::new().serialized_size(), 8);
                assert_eq!(vec![1_u64, 2].serialized_size(), 24);
                assert_eq!(
                    vec!["a".to_string(), "bc".to_string()].serialized_size(),
                    8 + 9 + 10
                );
                assert_eq!(None::<u64>.serialized_size(), 1);
                assert_eq!(Some(1_u64).serialized_size(), 9);
                assert_eq!(("a".to_string(), 1_u64).serialized_size(), 9 + 8);
                assert_eq!(PathBuf::from("ab").serialized_size(), 10);
                assert_eq!(
                    "127.0.0.1".parse::<IpAddr>().unwrap().serialized_size(),
                    8 + 9
                );
                assert_eq!(
                    "127.0.0.1:80"
                        .parse::<SocketAddr>()
                        .unwrap()
                        .serialized_size(),
                    8 + 12
                );
            }

            #[test]
            fn serialized_size_should_count_bytes_not_characters() {
                assert_eq!(
                    "žluť".to_string().serialized_size(),
                    8 + "žluť".len() as u64
                );
                assert_eq!(
                    PathBuf::from("日本").serialized_size(),
                    8 + "日本".len() as u64
                );
            }
        }
    }

    mod serialize_static {
        use super::*;

        mod serialized_size_static {
            use super::*;

            #[test]
            fn serialized_size_static_should_be_size_of_type() {
                assert_eq!(i64::serialized_size_static(), 8);
                assert_eq!(u64::serialized_size_static(), 8);
                assert_eq!(f64::serialized_size_static(), 8);
            }

            #[test]
            fn serialized_size_static_should_equal_instance_size() {
                assert_eq!(i64::serialized_size_static(), i64::MIN.serialized_size());
                assert_eq!(u64::serialized_size_static(), u64::MAX.serialized_size());
                assert_eq!(f64::serialized_size_static(), f64::NAN.serialized_size());
            }
        }
    }

    mod u64_at {
        use super::*;

        #[test]
        fn u64_at_should_read_little_endian_word() {
            let bytes = [1_u64.to_le_bytes(), 258_u64.to_le_bytes()].concat();

            assert_eq!(u64_at(&bytes, 0), 1);
            assert_eq!(u64_at(&bytes, 1), 258);
        }

        #[test]
        fn u64_at_should_read_boundary_words() {
            let bytes = [
                0_u64.to_le_bytes(),
                u64::MAX.to_le_bytes(),
                (1_u64 << 63).to_le_bytes(),
            ]
            .concat();

            assert_eq!(u64_at(&bytes, 0), 0);
            assert_eq!(u64_at(&bytes, 1), u64::MAX);
            assert_eq!(u64_at(&bytes, 2), 1 << 63);
        }

        #[test]
        fn u64_at_should_ignore_surrounding_bytes() {
            let mut bytes = vec![0xFF; 3];
            bytes.extend(7_u64.to_le_bytes());
            bytes.extend([0xFF; 3]);

            assert_eq!(u64_at(&bytes[3..], 0), 7);
        }

        #[test]
        #[should_panic]
        fn u64_at_past_end_should_panic() {
            u64_at(&[0; 8], 1);
        }

        #[test]
        #[should_panic]
        fn u64_at_partial_word_should_panic() {
            u64_at(&[0; 12], 1);
        }
    }
}
