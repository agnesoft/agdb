//! Raft consensus for agdb clusters, with resync as part of replication.
//!
//! A cluster is a fixed set of nodes that replicate a log of entries and apply it to a state
//! machine. The leader is the sole authority: it orders the entries, tracks the progress of every
//! follower and repairs a follower that falls behind or faults, by sending it a full snapshot or
//! the state of a single resource.
//!
//! A host builds a [`Node`] from [`Parts`]:
//! - a [`LogStore`] for the durable log: [`AgdbLog`] in production;
//! - a [`StateMachine`] that applies the entries and stamps each resource with the index of the
//!   last entry applied to it;
//! - a [`Transport`] to the other nodes, e.g. [`HttpTransport`], and a route of its own that passes
//!   the incoming messages to [`Node::handle`];
//! - a [`Staging`] area for snapshots in transfer, as files: [`FsStaging`];
//! - an agplatform clock. All time, file and HTTP access goes through agplatform.
//!
//! The sources:
//! - `raft.rs`: the protocol as a pure state machine: elections, replication, follower streams,
//!   resync.
//! - `node.rs`: the runtime that drives it with the inbox, timers, writer, applier and transport.
//! - `writer.rs`, `log_store.rs`, `agdb_log.rs`, `log_view.rs`, `accepted_log.rs`: the log.
//! - `applier.rs`, `state_machine.rs`: applying the committed entries in parallel by resource.
//! - `snapshot.rs`: staging of snapshot files and chunk checksums.
//! - `message.rs`, `transport.rs`: the wire.
//! - `config.rs`: the settings.
//! - `testing/`: test only, an in-memory log store, a state machine for tests and a
//!   deterministic cluster simulator.

mod accepted_log;
mod agdb_log;
mod applier;
mod config;
mod log_store;
mod log_view;
mod message;
mod node;
mod raft;
mod snapshot;
mod state_machine;
#[cfg(test)]
mod testing;
mod transport;
mod writer;

pub use agdb_log::AgdbLog;
pub use log_store::Data;
pub use log_store::HardState;
pub use log_store::LogOp;
pub use log_store::LogState;
pub use log_store::LogStore;
pub use log_store::StoreError;

pub use config::Config;
pub use config::ConfigError;
pub use message::Body;
pub use message::Chunk;
pub use message::Entry;
pub use message::Fault;
pub use message::LogId;
pub use message::Message;
pub use message::Payload;
pub use message::Reply;
pub use message::ReplyBody;
pub use message::ResourceMeta;
pub use message::SizedId;
pub use message::SnapshotMeta;
pub use message::WireError;
pub use message::decode;
pub use message::encode;

pub use log_store::Key;
pub use node::Node;
pub use node::NodeError;
pub use node::Parts;
pub use node::Proposal;
pub use raft::ClusterError;
pub use raft::ControlKind;
pub use raft::Effect;
pub use raft::Input;
pub use raft::Outbound;
pub use raft::PeerMode;
pub use raft::PeerStatus;
pub use raft::Raft;
pub use raft::Role;
pub use raft::StagedResource;
pub use raft::StagedSnapshot;
pub use raft::Status;
pub use raft::StreamError;
pub use raft::Target;
pub use snapshot::FsStaging;
pub use snapshot::SnapshotError;
pub use snapshot::Staging;
pub use snapshot::checksum;
pub use state_machine::Access;
pub use state_machine::MachineError;
pub use state_machine::Outcome;
pub use state_machine::StateMachine;
pub use transport::HttpTransport;
pub use transport::Transport;
pub use writer::Recovered;
