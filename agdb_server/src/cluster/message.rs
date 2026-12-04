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
//! - `Vote`: asks for the vote.
//! - `Snapshot` and `Resource`: the offer of a staged full snapshot, or of the snapshot of one
//!   resource with its stamp, that the receiver fetches from the sender as a stream of `Chunk`s,
//!   resumed from the offset it stored. A chunk carries the checksum of its data.
//!
//! A reply carries the receiver's term, applied index, faulted resources, whether it needs a whole
//! snapshot and up to where it reconciled the leader's outcomes, so the leader learns of faults on
//! its regular stream. Its outcome is `Appended` up to a durable match, `Conflict`
//! with a hint to skip back by whole terms, `Installing`, `Granted`, `Uninformed` for a restarted
//! node that has not heard a leader yet, `Refused`, `Received` with the snapshot bytes stored,
//! `StaleTerm`, `ClusterMismatch` or `Failed`.
//!
//! The nodes of a cluster run the same version of the format. `decode` requires the bytes to hold
//! exactly one value.

use agdb::AgdbSerialize;
use agdb::DbSerialize;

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
    },
    Snapshot {
        meta: SnapshotMeta,
    },
    Resource {
        meta: ResourceMeta<R>,
    },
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
    let value = V::deserialize(bytes).map_err(|e| WireError(e.description))?;
    let size = value.serialized_size();

    if size != bytes.len() as u64 {
        return Err(WireError(format!(
            "message has {} bytes, expected {size}",
            bytes.len()
        )));
    }

    Ok(value)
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
            },
            Body::Snapshot {
                meta: SnapshotMeta {
                    id: 4,
                    last: LogId { index: 9, term: 3 },
                    size: 100,
                },
            },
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
}
