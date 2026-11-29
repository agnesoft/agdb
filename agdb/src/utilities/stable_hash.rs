use std::ops::BitXor;

const HASH_CONSTANT: u64 = 0x517cc1b727220a95;

pub trait StableHash {
    fn stable_hash(&self) -> u64;

    fn add_to_hash(hash: &mut u64, value: u64) {
        *hash = hash
            .rotate_left(5)
            .bitxor(value)
            .wrapping_mul(HASH_CONSTANT);
    }
}

impl StableHash for i64 {
    fn stable_hash(&self) -> u64 {
        *self as u64
    }
}

impl StableHash for u64 {
    fn stable_hash(&self) -> u64 {
        *self
    }
}

impl StableHash for String {
    fn stable_hash(&self) -> u64 {
        self.as_bytes().stable_hash()
    }
}

impl StableHash for &[u8] {
    fn stable_hash(&self) -> u64 {
        const CHUNK_SIZE: usize = std::mem::size_of::<u64>();
        let chunks = self.len() / CHUNK_SIZE;
        let remainder = self.len() % CHUNK_SIZE;
        let mut hash = 0_u64;

        for chunk in 0..chunks {
            let begin = chunk * CHUNK_SIZE;
            let end = begin + CHUNK_SIZE;
            let mut data = [0_u8; CHUNK_SIZE];
            data.copy_from_slice(&self[begin..end]);
            Self::add_to_hash(&mut hash, u64::from_le_bytes(data).stable_hash());
        }

        if remainder != 0 {
            let begin = chunks * CHUNK_SIZE;
            let end = begin + remainder;
            let mut data = [0_u8; CHUNK_SIZE];
            data[0..remainder].copy_from_slice(&self[begin..end]);
            Self::add_to_hash(&mut hash, u64::from_le_bytes(data).stable_hash());
        }

        Self::add_to_hash(&mut hash, (self.len() as u64).stable_hash());

        hash
    }
}

impl StableHash for Vec<u8> {
    fn stable_hash(&self) -> u64 {
        self.as_slice().stable_hash()
    }
}

impl<T: StableHash> StableHash for Vec<T> {
    fn stable_hash(&self) -> u64 {
        let mut hash = 0_u64;

        for value in self {
            Self::add_to_hash(&mut hash, value.stable_hash());
        }

        Self::add_to_hash(&mut hash, (self.len() as u64).stable_hash());

        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod stable_hash {
        use super::*;

        mod add_to_hash {
            use super::*;

            #[test]
            fn add_to_hash_should_rotate_xor_and_multiply() {
                let mut hash = 0_u64;

                <u64 as StableHash>::add_to_hash(&mut hash, 1);
                assert_eq!(hash, 0x517cc1b727220a95);

                let mut hash = 1_u64;
                <u64 as StableHash>::add_to_hash(&mut hash, 2);
                assert_eq!(hash, 0xd291ba53328567ca);
            }

            #[test]
            fn add_to_hash_should_wrap_instead_of_overflow() {
                let mut hash = u64::MAX;

                <u64 as StableHash>::add_to_hash(&mut hash, u64::MAX);

                assert_eq!(
                    hash,
                    u64::MAX
                        .rotate_left(5)
                        .bitxor(u64::MAX)
                        .wrapping_mul(HASH_CONSTANT)
                );
            }

            #[test]
            fn add_to_hash_should_depend_on_order() {
                let mut ab = 0_u64;
                <u64 as StableHash>::add_to_hash(&mut ab, 1);
                <u64 as StableHash>::add_to_hash(&mut ab, 2);
                let mut ba = 0_u64;
                <u64 as StableHash>::add_to_hash(&mut ba, 2);
                <u64 as StableHash>::add_to_hash(&mut ba, 1);

                assert_ne!(ab, ba);
            }
        }

        #[allow(clippy::module_inception)]
        mod stable_hash {
            use super::*;

            #[test]
            fn stable_hash_i64_should_reinterpret_bits() {
                assert_eq!(10_i64.stable_hash(), 10_u64);
                assert_eq!((-1_i64).stable_hash(), u64::MAX);
                assert_eq!(i64::MIN.stable_hash(), 1 << 63);
                assert_eq!(0_i64.stable_hash(), 0);
            }

            #[test]
            fn stable_hash_u64_should_be_identity() {
                for value in [0_u64, 1, 10, u64::MAX] {
                    assert_eq!(value.stable_hash(), value);
                }
            }

            #[test]
            fn stable_hash_string_should_equal_hash_of_bytes() {
                for text in ["", " ", "a", "Hello, World!", "12345678", "žluťoučký"] {
                    assert_eq!(
                        text.to_string().stable_hash(),
                        text.as_bytes().stable_hash()
                    );
                }
            }

            #[test]
            fn stable_hash_string_should_distinguish_values() {
                let string_hash = "Hello, World!".to_string().stable_hash();

                assert_ne!(string_hash, 0);
                assert_ne!(" ".to_string().stable_hash(), 0);
                assert_ne!(string_hash, "Hello".to_string().stable_hash());
                assert_eq!(string_hash, "Hello, World!".to_string().stable_hash());
            }

            #[test]
            fn stable_hash_bytes_should_match_pinned_values() {
                assert_eq!(b"".as_slice().stable_hash(), 0);
                assert_eq!(b"a".as_slice().stable_hash(), 0x7fb9150e5f1b3601);
                assert_eq!(b"12345678".as_slice().stable_hash(), 0x2261345ac88ecb59);
                assert_eq!(b"123456789".as_slice().stable_hash(), 0xa94f72bccecbea78);
            }

            #[test]
            fn stable_hash_bytes_should_include_length_for_zero_padding() {
                assert_ne!(
                    b"a".as_slice().stable_hash(),
                    b"a\0".as_slice().stable_hash()
                );
                assert_ne!(b"".as_slice().stable_hash(), b"\0".as_slice().stable_hash());
            }

            #[test]
            fn stable_hash_bytes_should_handle_chunk_boundaries() {
                let mut seen = std::collections::HashSet::new();

                for len in 0..=40_usize {
                    let bytes: Vec<u8> = (0..len as u8).collect();
                    assert!(seen.insert(bytes.as_slice().stable_hash()), "len {len}");
                }
            }

            #[test]
            fn stable_hash_vec_u8_should_equal_hash_of_slice() {
                let bytes = vec![1_u8, 2, 3];

                assert_ne!(bytes.stable_hash(), 0);
                assert_ne!(vec![0_u8].stable_hash(), 0);
                assert_ne!(bytes.stable_hash(), vec![3_u8, 2, 1].stable_hash());
                assert_eq!(bytes.stable_hash(), vec![1_u8, 2, 3].stable_hash());
                assert_eq!(bytes.stable_hash(), bytes.as_slice().stable_hash());
            }

            #[test]
            fn stable_hash_vec_u8_should_hash_large_input_deterministically() {
                let bytes = vec![0xAB_u8; 1 << 20];

                assert_eq!(bytes.stable_hash(), bytes.clone().stable_hash());
            }

            #[test]
            fn stable_hash_vec_of_values_should_combine_element_hashes() {
                let vec_hash = vec![1_u64, 2, 3].stable_hash();

                assert_eq!(vec_hash, 0xc1863e4e807e0c0c);
                assert_eq!(vec_hash, vec![1_i64, 2, 3].stable_hash());
                assert_ne!(vec![0_u64].stable_hash(), 0);
                assert_ne!(vec_hash, vec![3_u64, 2, 1].stable_hash());
            }

            #[test]
            fn stable_hash_vec_of_values_empty_should_be_zero() {
                assert_eq!(Vec::<u64>::new().stable_hash(), 0);
                assert_eq!(Vec::<String>::new().stable_hash(), 0);
            }

            #[test]
            fn stable_hash_vec_of_strings_should_depend_on_boundaries() {
                let joined = vec!["ab".to_string(), "c".to_string()];
                let split = vec!["a".to_string(), "bc".to_string()];

                assert_ne!(joined.stable_hash(), split.stable_hash());
            }
        }
    }
}
