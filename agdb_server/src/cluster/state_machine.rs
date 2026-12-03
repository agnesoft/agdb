//! The contract between the cluster and the replicated state machine of the host.
//!
//! The state is divided into resources. Each entry declares the resources it reads and writes;
//! entries that do not conflict are applied in parallel and a barrier entry runs alone.
//!
//! Every resource carries a stamp, the index of the last entry applied to it. The effect of an
//! entry on all the resources it writes and their stamps are persisted in one transaction. The
//! stamps make applying idempotent: an entry at or below the stamps of the resources it writes must
//! be reported as skipped, so a restart, a snapshot install or a resource install simply replays
//! the entries above the stamps. The cluster never applies an entry at or below the stamps of only
//! some of the resources it writes. `stamp` returns the stamp of a resource, 0 for one the
//! machine does not hold.
//!
//! Applying an entry ends as one of:
//! - `Done(output)`: applied.
//! - `Failed(output)`: a deterministic error of the entry, an output too. The nodes compare which
//!   entries failed and resync the resources of one whose outcome differs from the leader's.
//! - `Skipped`: applied before, as above.
//! - `Fault(resources)`: applying failed on this node only, e.g. on I/O. The resources are faulted:
//!   the entry and every later entry touching them wait until the leader resyncs them. No resources
//!   fault every resource of the entry, a barrier then needs a whole snapshot.
//!
//! Snapshots are files, so a state of any size streams without being held in memory:
//! - `snapshot` writes every resource with its stamp into the file at `path` as one consistent cut
//!   at or above the applied entries, while entries keep being applied.
//! - `install` replaces the whole state with the snapshot in the file at `path` while nothing is
//!   applied. It may move the file away and must make the installed state durable.
//! - `snapshot_resource` and `install_resource` do the same for one resource while no entry
//!   touching it runs. `snapshot_resource` returns the stamp of the resource in the file. A
//!   resource the machine does not hold, e.g. one deleted by a later entry, is written as empty
//!   with the stamp 0, and installing an empty resource removes it.
//!
//! The paths are on the file system of the host platform.

use crate::cluster::log_store::Data;
use crate::cluster::log_store::Key;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access<R> {
    Resources { read: Vec<R>, write: Vec<R> },
    Barrier,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome<R, O> {
    Done(O),
    Failed(O),
    Skipped,
    Fault(Vec<R>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineError(pub String);

pub trait StateMachine<T: Data>: Send + Sync + 'static {
    type Resource: Key;
    type Output: Send + 'static;

    fn access(&self, data: &T) -> Access<Self::Resource>;

    fn apply(&self, index: u64, data: &T) -> Outcome<Self::Resource, Self::Output>;

    fn abandon(&self, index: u64, data: &T) -> Outcome<Self::Resource, Self::Output>;

    fn stamp(&self, resource: &Self::Resource) -> Result<u64, MachineError>;

    fn snapshot(&self, path: &Path) -> Result<(), MachineError>;

    fn install(&self, path: &Path) -> Result<(), MachineError>;

    fn snapshot_resource(
        &self,
        resource: &Self::Resource,
        path: &Path,
    ) -> Result<u64, MachineError>;

    fn install_resource(&self, resource: &Self::Resource, path: &Path) -> Result<(), MachineError>;
}
