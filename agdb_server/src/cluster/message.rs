//! The wire messages between the nodes of a cluster, serialized with agdb.
//!
//! Every message carries the cluster hash, the sender, the receiver and the sender's term. An entry
//! is at a log position, its index (1-based, 0 is the empty log) and the term it was proposed in.
//! Its payload is `Noop` (the first entry of a leader) or `Data`. The outcome of an entry is a
//! property of its index: the entry is applied unless the log records it abandoned. An election
//! compares only the last entries, so the outcome rides an entry: the leader records the outcome of
//! its faulted entries as `Abandon`s on a noop it appends. An `Abandon` names the `index` of the
//! faulted entry and the leader `origin` that gave up on its faulted `resources` there, or on
//! everything with `snapshot` when it faulted on an entry naming no resource. The other nodes take
//! the leader's copy of them. A `Resource` copy carries its `stamp`, the last entry that wrote it,
//! and the index the leader had `admitted` when it took the copy.
//! The bodies:
//! - `Append`: the entries after a previous entry the follower must hold, with the leader's commit,
//!   the outcomes of its applied entries and its view of every node: the applied index, whether
//!   it replicates and whether it resyncs. Without entries it is the heartbeat.
//! - `PreVote`: asks whether the sender could win an election in the next term without starting it,
//!   so a node that comes back from a partition does not disturb the cluster.
//! - `Vote`: asks for the vote, with `handover` when the leader handed its leadership over to the
//!   sender, so the other nodes grant it while they still hear that leader.
//! - `Snapshot` and `Resource`: the offer of a staged full snapshot, or of the snapshot of one
//!   resource with its stamp, that the receiver fetches from the sender as a stream of `Chunk`s,
//!   resumed from the offset it stored. A chunk carries the checksum of its data.
//! - `TakeOver`: the leader hands its leadership over to the receiver, which stands for election
//!   at once.
//!
//! A reply carries the receiver's term, applied index, faulted resources, whether it needs a whole
//! snapshot and up to where it reconciled the leader's outcomes, so the leader learns of faults on
//! its regular stream. Its outcome is `Appended` up to a durable match, `Conflict`
//! with a hint to skip back by whole terms, `Installing`, `Granted`, `Uninformed` for a restarted
//! node that has not heard a leader yet, `Refused`, `Received` with the snapshot bytes stored,
//! `StaleTerm`, `ClusterMismatch` or `Failed`.
//!
//! The nodes of a cluster run the same version of the format. `decode` requires the bytes to hold
//! exactly one value. `pack` prefixes the serialized message with its encoding: raw, or zstd at
//! level 1 from 128 bytes on when that is smaller, and `pack_blocking` does so on a blocking thread
//! for a message of 64 KiB or more. `unpack` takes either and refuses a compressed message that
//! would be larger than `max` before decompressing it.

use agdb::AgdbSerialize;
use agdb::DbSerialize;
use std::io::Cursor;

const RAW: u8 = 0;
const ZSTD: u8 = 1;
const COMPRESS_FROM: usize = 128;
const BLOCKING_FROM: u64 = 64 * 1024;
const LEVEL: i32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, DbSerialize)]
pub struct LogId {
    pub index: u64,
    pub term: u64,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub enum Payload<T> {
    Noop,
    Data(T),
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct Abandon<R> {
    pub index: u64,
    pub origin: u64,
    pub resources: Vec<R>,
    pub snapshot: bool,
}

impl<T> Payload<T> {
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Payload<U> {
        match self {
            Payload::Noop => Payload::Noop,
            Payload::Data(data) => Payload::Data(f(data)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct Entry<T, R> {
    pub index: u64,
    pub term: u64,
    pub payload: Payload<T>,
    pub abandons: Vec<Abandon<R>>,
}

impl<T, R> Entry<T, R> {
    pub fn id(&self) -> LogId {
        LogId {
            index: self.index,
            term: self.term,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizedId {
    pub id: LogId,
    pub size: u64,
}

#[cfg(test)]
impl<T, R> Entry<T, R>
where
    Entry<T, R>: AgdbSerialize,
{
    pub fn sized_id(&self) -> SizedId {
        SizedId {
            id: self.id(),
            size: self.serialized_size(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct SnapshotMeta {
    pub id: u64,
    pub last: LogId,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct ResourceMeta<R> {
    pub id: u64,
    pub resource: R,
    pub stamp: u64,
    pub admitted: u64,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct Chunk {
    pub offset: u64,
    pub data: Vec<u8>,
    pub crc: u64,
}

/// The failed and unknown outcomes of the entries in `from + 1..=through`, every other one is done.
#[derive(Clone, Debug, Default, PartialEq, DbSerialize)]
pub struct Outcomes {
    pub from: u64,
    pub through: u64,
    pub failed: Vec<u64>,
    pub unknown: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, DbSerialize)]
pub struct NodeView {
    pub applied: u64,
    pub live: bool,
    pub resync: bool,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub enum Body<T, R> {
    Append {
        prev: LogId,
        entries: Vec<Entry<T, R>>,
        commit: u64,
        outcomes: Outcomes,
        view: Vec<NodeView>,
    },
    PreVote {
        last: LogId,
    },
    Vote {
        last: LogId,
        handover: bool,
    },
    Snapshot {
        meta: SnapshotMeta,
    },
    Resource {
        meta: ResourceMeta<R>,
    },
    TakeOver,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct Message<T, R> {
    pub hash: u64,
    pub from: u64,
    pub to: u64,
    pub term: u64,
    pub body: Body<T, R>,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub enum ReplyBody {
    Appended { matched: u64 },
    Conflict { term: u64, index: u64 },
    Installing,
    Granted,
    Uninformed,
    Refused,
    Received { offset: u64 },
    StaleTerm,
    ClusterMismatch,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, DbSerialize)]
pub struct Fault<R> {
    pub resource: R,
    pub since: u64,
}

#[derive(Clone, Debug, PartialEq, DbSerialize)]
pub struct Reply<R> {
    pub hash: u64,
    pub from: u64,
    pub term: u64,
    pub body: ReplyBody,
    pub applied: u64,
    pub faults: Vec<Fault<R>>,
    pub needs_snapshot: bool,
    pub reconciled: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WireError(pub String);

pub fn encode<V: AgdbSerialize>(value: &V) -> Vec<u8> {
    value.serialize()
}

pub fn decode<V: AgdbSerialize>(bytes: &[u8]) -> Result<V, WireError> {
    let (value, size) =
        V::deserialize_from(bytes).map_err(|e| WireError(e.into_details().description))?;

    if size != bytes.len() {
        return Err(WireError(format!(
            "message has {} bytes, expected {size}",
            bytes.len()
        )));
    }

    Ok(value)
}

pub fn pack<V: AgdbSerialize>(value: &V) -> Vec<u8> {
    let mut raw = Vec::with_capacity(1 + value.serialized_size() as usize);
    raw.push(RAW);
    value.serialize_into(&mut raw);

    if raw.len() <= COMPRESS_FROM {
        return raw;
    }

    let mut packed = Cursor::new(Vec::with_capacity(1 + zstd_safe::compress_bound(raw.len())));
    packed.get_mut().push(ZSTD);
    packed.set_position(1);

    match zstd_safe::compress(&mut packed, &raw[1..], LEVEL) {
        Ok(size) if size + 1 < raw.len() => packed.into_inner(),
        _ => raw,
    }
}

pub async fn pack_blocking<V: AgdbSerialize + Send + 'static>(value: V) -> Vec<u8> {
    if value.serialized_size() < BLOCKING_FROM {
        return pack(&value);
    }

    tokio::task::spawn_blocking(move || pack(&value))
        .await
        .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
}

pub fn unpack<V: AgdbSerialize>(bytes: &[u8], max: u64) -> Result<V, WireError> {
    match bytes.split_first() {
        Some((&RAW, raw)) => decode(raw),
        Some((&ZSTD, compressed)) => {
            let size = zstd_safe::get_frame_content_size(compressed)
                .ok()
                .flatten()
                .filter(|size| *size <= max)
                .ok_or_else(|| {
                    WireError(format!("compressed message is not of at most {max} bytes"))
                })?;
            let mut raw = Vec::with_capacity(size as usize);
            zstd_safe::decompress(&mut raw, compressed)
                .map_err(|code| WireError(zstd_safe::get_error_name(code).to_string()))?;
            decode(&raw)
        }
        _ => Err(WireError("message of an unknown encoding".to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: u64, term: u64, payload: Payload<u64>) -> Entry<u64, String> {
        Entry {
            index,
            term,
            payload,
            abandons: vec![],
        }
    }

    fn bodies() -> Vec<Body<u64, String>> {
        vec![
            Body::Append {
                prev: LogId { index: 1, term: 1 },
                entries: vec![
                    entry(2, 1, Payload::Noop),
                    entry(3, 2, Payload::Data(7)),
                    Entry {
                        abandons: vec![Abandon {
                            index: 3,
                            origin: 1,
                            resources: vec!["db".to_string()],
                            snapshot: false,
                        }],
                        ..entry(4, 2, Payload::Noop)
                    },
                ],
                commit: 1,
                outcomes: Outcomes {
                    from: 1,
                    through: 3,
                    failed: vec![2],
                    unknown: vec![3],
                },
                view: vec![
                    NodeView {
                        applied: 3,
                        live: true,
                        resync: false,
                    },
                    NodeView {
                        applied: 1,
                        live: false,
                        resync: true,
                    },
                ],
            },
            Body::PreVote {
                last: LogId { index: 3, term: 2 },
            },
            Body::Vote {
                last: LogId { index: 3, term: 2 },
                handover: true,
            },
            Body::Snapshot {
                meta: SnapshotMeta {
                    id: 4,
                    last: LogId { index: 9, term: 3 },
                    size: 100,
                },
            },
            Body::TakeOver,
            Body::Resource {
                meta: ResourceMeta {
                    id: 5,
                    resource: "db".to_string(),
                    stamp: 8,
                    admitted: 8,
                    size: 3,
                },
            },
        ]
    }

    fn replies() -> Vec<Reply<String>> {
        [
            ReplyBody::Appended { matched: 3 },
            ReplyBody::Conflict { term: 2, index: 5 },
            ReplyBody::Installing,
            ReplyBody::Granted,
            ReplyBody::Uninformed,
            ReplyBody::Refused,
            ReplyBody::Received { offset: 7 },
            ReplyBody::StaleTerm,
            ReplyBody::ClusterMismatch,
            ReplyBody::Failed,
        ]
        .into_iter()
        .map(|body| Reply {
            hash: 1,
            from: 2,
            term: 3,
            body,
            applied: 4,
            faults: vec![Fault {
                resource: "db".to_string(),
                since: 4,
            }],
            needs_snapshot: true,
            reconciled: 5,
        })
        .collect()
    }

    mod entry {
        use super::*;

        mod id {
            use super::*;

            #[test]
            fn id_should_be_index_and_term() {
                // GIVEN
                let entry = entry(4, 2, Payload::Noop);

                // WHEN
                let id = entry.id();

                // THEN
                assert_eq!(id, LogId { index: 4, term: 2 });
            }
        }
    }

    mod encode {
        use super::*;

        #[test]
        fn encode_should_round_trip_a_snapshot_chunk_and_reject_truncation() {
            let chunk = Chunk {
                offset: 7,
                data: vec![1, 2, 3],
                crc: 42,
            };
            let contents = encode(&chunk.clone());
            assert_eq!(decode::<Chunk>(&contents), Ok(chunk));
            for end in 0..contents.len() {
                assert!(decode::<Chunk>(&contents[..end]).is_err());
            }
        }

        #[test]
        fn encode_should_round_trip_every_message() {
            for body in bodies() {
                // GIVEN
                let message = Message {
                    hash: 1,
                    from: 0,
                    to: 2,
                    term: 3,
                    body,
                };

                // WHEN
                let bytes = encode(&message);

                // THEN
                assert_eq!(decode::<Message<u64, String>>(&bytes), Ok(message));
            }
        }

        #[test]
        fn encode_should_round_trip_every_reply() {
            for reply in replies() {
                // GIVEN
                let bytes = encode(&reply);

                // WHEN
                let decoded = decode::<Reply<String>>(&bytes);

                // THEN
                assert_eq!(decoded, Ok(reply));
            }
        }
    }

    mod decode {
        use super::*;

        #[test]
        fn decode_truncated_bytes_should_fail() {
            for body in bodies() {
                // GIVEN
                let bytes = encode(&Message {
                    hash: 1,
                    from: 0,
                    to: 2,
                    term: 3,
                    body,
                });

                for len in 0..bytes.len() {
                    // WHEN
                    let result = decode::<Message<u64, String>>(&bytes[..len]);

                    // THEN
                    assert!(result.is_err(), "decoded {len} of {} bytes", bytes.len());
                }
            }
        }

        #[test]
        fn decode_truncated_replies_should_fail() {
            for reply in replies() {
                // GIVEN
                let bytes = encode(&reply);
                let numbered = encode(&Reply {
                    hash: reply.hash,
                    from: reply.from,
                    term: reply.term,
                    body: reply.body.clone(),
                    applied: reply.applied,
                    faults: vec![Fault {
                        resource: 7_u64,
                        since: 4,
                    }],
                    needs_snapshot: reply.needs_snapshot,
                    reconciled: reply.reconciled,
                });

                for len in 0..bytes.len() {
                    // WHEN
                    let result = decode::<Reply<String>>(&bytes[..len]);

                    // THEN
                    assert!(result.is_err(), "decoded {len} of {} bytes", bytes.len());
                }

                for len in 0..numbered.len() {
                    // WHEN
                    let result = decode::<Reply<u64>>(&numbered[..len]);

                    // THEN
                    assert!(result.is_err(), "decoded {len} of {} bytes", numbered.len());
                }
            }
        }

        #[test]
        fn decode_trailing_bytes_should_fail() {
            // GIVEN
            let mut bytes = encode(&replies()[0]);
            bytes.push(0);

            // WHEN
            let result = decode::<Reply<String>>(&bytes);

            // THEN
            assert_eq!(
                result,
                Err(WireError(format!(
                    "message has {} bytes, expected {}",
                    bytes.len(),
                    bytes.len() - 1
                )))
            );
        }
    }

    fn chunk(data: Vec<u8>) -> Chunk {
        Chunk {
            offset: 0,
            crc: 0,
            data,
        }
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;

        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    mod pack {
        use super::*;

        #[test]
        fn pack_of_a_small_message_should_keep_it_raw() {
            // GIVEN
            let reply = replies()[0].clone();

            // WHEN
            let bytes = pack(&reply);

            // THEN
            assert_eq!(bytes[0], RAW);
            assert_eq!(bytes[1..], encode(&reply));
            assert_eq!(unpack::<Reply<String>>(&bytes, 0), Ok(reply));
        }

        #[test]
        fn pack_of_a_large_compressible_message_should_compress_it() {
            // GIVEN
            let chunk = chunk(vec![7; 64 * 1024]);

            // WHEN
            let bytes = pack(&chunk);

            // THEN
            assert_eq!(bytes[0], ZSTD);
            assert!(bytes.len() < 1024);
            assert_eq!(unpack::<Chunk>(&bytes, 1 << 20), Ok(chunk));
        }

        #[tokio::test]
        async fn pack_blocking_should_pack_small_and_large_messages_alike() {
            // GIVEN
            let small = chunk(vec![7; 1024]);
            let large = chunk(vec![7; 1024 * 1024]);

            // WHEN
            let small_bytes = pack_blocking(small.clone()).await;
            let large_bytes = pack_blocking(large.clone()).await;

            // THEN
            assert_eq!(small_bytes, pack(&small));
            assert_eq!(large_bytes, pack(&large));
        }

        #[tokio::test]
        #[should_panic(expected = "serialize")]
        async fn pack_blocking_of_a_panicking_message_should_panic() {
            // GIVEN
            struct Panicking;

            impl AgdbSerialize for Panicking {
                fn serialize_into(&self, _bytes: &mut Vec<u8>) {
                    panic!("serialize");
                }

                fn deserialize_from(_bytes: &[u8]) -> Result<(Self, usize), agdb::DbError> {
                    Ok((Self, 0))
                }

                fn serialized_size(&self) -> u64 {
                    BLOCKING_FROM
                }
            }

            assert_eq!(Panicking::deserialize_from(&[]).unwrap().1, 0);

            // WHEN
            pack_blocking(Panicking).await;
        }

        #[test]
        fn pack_of_a_large_incompressible_message_should_keep_it_raw() {
            // GIVEN
            let chunk = chunk(noise(COMPRESS_FROM * 4));

            // WHEN
            let bytes = pack(&chunk);

            // THEN
            assert_eq!(bytes[0], RAW);
            assert_eq!(unpack::<Chunk>(&bytes, 0), Ok(chunk));
        }
    }

    mod unpack {
        use super::*;

        #[test]
        fn unpack_of_a_message_decompressing_past_the_bound_should_fail() {
            // GIVEN
            let bytes = pack(&chunk(vec![7; 64 * 1024]));

            // WHEN
            let result = unpack::<Chunk>(&bytes, 1024);

            // THEN
            assert_eq!(
                result,
                Err(WireError(
                    "compressed message is not of at most 1024 bytes".to_string()
                ))
            );
        }

        #[test]
        fn unpack_of_a_corrupt_compressed_message_should_fail() {
            // GIVEN
            let bytes = pack(&chunk(vec![7; 64 * 1024]));

            // WHEN
            let garbage = unpack::<Chunk>(&[ZSTD, 1, 2, 3], 1 << 20);
            let truncated = unpack::<Chunk>(&bytes[..bytes.len() - 4], 1 << 20);

            // THEN
            assert!(garbage.is_err());
            assert!(truncated.is_err());
        }

        #[test]
        fn unpack_of_an_unknown_encoding_should_fail() {
            let error = Err(WireError("message of an unknown encoding".to_string()));
            assert_eq!(unpack::<Chunk>(&[], 0), error);
            assert_eq!(unpack::<Chunk>(&[2, 0], 0), error);
        }
    }
}
