//! Test-only support: an in-memory log store, a state machine with fault injection and a
//! deterministic simulator of a whole cluster driving the pure raft.

mod raft_simulator;
mod test_log;
mod test_machine;

pub(crate) use test_log::TestLog;
pub(crate) use test_machine::Gate;
pub(crate) use test_machine::TestMachine;
