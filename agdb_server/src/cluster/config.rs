//! The settings of a cluster node, the same on every node except its index.
//!
//! The hash identifies the cluster, e.g. a hash of its addresses, and a message of another cluster
//! is refused. `Config::new` gives the defaults:
//! - a heartbeat every second, an election after 3 s without a leader plus 1 s per node index so
//!   that one node usually wins, and an rpc timeout of 2 s;
//! - up to 1000 applied entries and at most 1 GiB kept in the log, the bytes also capping how long
//!   the leader keeps the log for a lagging follower or one receiving a snapshot;
//! - the log and a staged snapshot kept for a follower heard within 5 minutes, e.g. one restarting,
//!   while staging a new snapshot needs one heard within the term timeout;
//! - at most 64 MiB of entries pending apply on every node: the leader refuses proposals past it
//!   as busy and every node admits entries to its applier only below it;
//! - appends and snapshot chunks of up to 4 MiB;
//! - a full snapshot instead of resyncing more than 64 faulted resources one by one;
//! - retries of failed stages backing off from 100 ms to 30 s, a faulted entry is never retried.
//!
//! An entry larger than an append is refused. The route of the host must accept a message of
//! `max_message_size`: the larger of an append and a chunk plus 64 KiB for the rest of the
//! message, a resource key included.
//!
//! `validate` rejects a config that cannot form a working cluster instead of correcting it: a size,
//! heartbeat interval, rpc timeout, backoff or limit of zero, an index outside of the cluster, a
//! term timeout not longer than the heartbeat interval, an rpc timeout not shorter than the term
//! timeout, a hold timeout shorter than the term timeout, a backoff maximum below its minimum or a
//! byte budget smaller than an append. A node does not start with an invalid config.

use std::time::Duration;

// WHY: the fields of a message besides its entries or chunk, a resource key included.
const MESSAGE_ENVELOPE: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub index: u64,
    pub size: u64,
    pub hash: u64,
    pub heartbeat_interval: Duration,
    pub term_timeout: Duration,
    pub election_factor: Duration,
    pub rpc_timeout: Duration,
    pub hold_timeout: Duration,
    pub max_log_entries: u64,
    pub max_log_bytes: u64,
    pub max_pending_bytes: u64,
    pub max_append_size: u64,
    pub chunk_size: u64,
    pub max_faults: u64,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigError(pub String);

impl Config {
    pub fn new(index: u64, size: u64, hash: u64) -> Self {
        Self {
            index,
            size,
            hash,
            heartbeat_interval: Duration::from_millis(1000),
            term_timeout: Duration::from_millis(3000),
            election_factor: Duration::from_millis(1000),
            rpc_timeout: Duration::from_millis(2000),
            hold_timeout: Duration::from_secs(300),
            max_log_entries: 1000,
            max_log_bytes: 1024 * 1024 * 1024,
            max_pending_bytes: 64 * 1024 * 1024,
            max_append_size: 4 * 1024 * 1024,
            chunk_size: 4 * 1024 * 1024,
            max_faults: 64,
            backoff_min: Duration::from_millis(100),
            backoff_max: Duration::from_secs(30),
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let fail = |message: &str| Err(ConfigError(message.to_string()));

        if self.size == 0 {
            return fail("size must be greater than 0");
        }

        if self.index >= self.size {
            return fail("index must be less than size");
        }

        if self.heartbeat_interval.is_zero() {
            return fail("heartbeat_interval must be greater than 0");
        }

        if self.term_timeout <= self.heartbeat_interval {
            return fail("term_timeout must be greater than heartbeat_interval");
        }

        if self.rpc_timeout.is_zero() {
            return fail("rpc_timeout must be greater than 0");
        }

        if self.rpc_timeout >= self.term_timeout {
            return fail("rpc_timeout must be less than term_timeout");
        }

        if self.hold_timeout < self.term_timeout {
            return fail("hold_timeout must not be less than term_timeout");
        }

        if self.max_log_entries == 0 {
            return fail("max_log_entries must be greater than 0");
        }

        if self.max_append_size == 0 {
            return fail("max_append_size must be greater than 0");
        }

        if self.chunk_size == 0 {
            return fail("chunk_size must be greater than 0");
        }

        if self.max_faults == 0 {
            return fail("max_faults must be greater than 0");
        }

        if self.max_log_bytes < self.max_append_size {
            return fail("max_log_bytes must not be less than max_append_size");
        }

        if self.max_pending_bytes < self.max_append_size {
            return fail("max_pending_bytes must not be less than max_append_size");
        }

        if self.backoff_min.is_zero() {
            return fail("backoff_min must be greater than 0");
        }

        if self.backoff_max < self.backoff_min {
            return fail("backoff_max must not be less than backoff_min");
        }

        Ok(())
    }

    pub fn max_message_size(&self) -> u64 {
        self.max_append_size.max(self.chunk_size) + MESSAGE_ENVELOPE
    }

    pub(crate) fn quorum(&self) -> usize {
        (self.size / 2 + 1) as usize
    }

    pub(crate) fn election_delay(&self) -> Duration {
        self.term_timeout + self.election_factor.saturating_mul(self.index as u32)
    }

    pub(crate) fn retry_delay(&self) -> Duration {
        self.heartbeat_interval + self.election_factor.saturating_mul(self.index as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod config {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_be_valid() {
                // GIVEN
                let config = Config::new(2, 3, 7);

                // WHEN
                let result = config.validate();

                // THEN
                assert_eq!(result, Ok(()));
                assert_eq!((config.index, config.size, config.hash), (2, 3, 7));
            }
        }

        mod validate {
            use super::*;

            type Mutation = fn(&mut Config);

            #[test]
            fn validate_invalid_settings_should_fail_with_the_rule() {
                // GIVEN
                let cases: Vec<(Mutation, &str)> = vec![
                    (|c| c.size = 0, "size must be greater than 0"),
                    (|c| c.index = 3, "index must be less than size"),
                    (
                        |c| c.heartbeat_interval = Duration::ZERO,
                        "heartbeat_interval must be greater than 0",
                    ),
                    (
                        |c| c.term_timeout = c.heartbeat_interval,
                        "term_timeout must be greater than heartbeat_interval",
                    ),
                    (
                        |c| c.rpc_timeout = Duration::ZERO,
                        "rpc_timeout must be greater than 0",
                    ),
                    (
                        |c| c.rpc_timeout = c.term_timeout,
                        "rpc_timeout must be less than term_timeout",
                    ),
                    (
                        |c| c.hold_timeout = c.term_timeout - Duration::from_millis(1),
                        "hold_timeout must not be less than term_timeout",
                    ),
                    (
                        |c| c.max_log_entries = 0,
                        "max_log_entries must be greater than 0",
                    ),
                    (
                        |c| c.max_append_size = 0,
                        "max_append_size must be greater than 0",
                    ),
                    (|c| c.chunk_size = 0, "chunk_size must be greater than 0"),
                    (|c| c.max_faults = 0, "max_faults must be greater than 0"),
                    (
                        |c| c.max_log_bytes = c.max_append_size - 1,
                        "max_log_bytes must not be less than max_append_size",
                    ),
                    (
                        |c| c.max_pending_bytes = c.max_append_size - 1,
                        "max_pending_bytes must not be less than max_append_size",
                    ),
                    (
                        |c| c.backoff_min = Duration::ZERO,
                        "backoff_min must be greater than 0",
                    ),
                    (
                        |c| c.backoff_max = c.backoff_min / 2,
                        "backoff_max must not be less than backoff_min",
                    ),
                ];

                for (change, message) in cases {
                    let mut config = Config::new(0, 3, 0);
                    change(&mut config);

                    // WHEN
                    let result = config.validate();

                    // THEN
                    assert_eq!(result, Err(ConfigError(message.to_string())));
                }
            }
        }

        mod max_message_size {
            use super::*;

            #[test]
            fn max_message_size_should_fit_the_larger_payload_and_the_envelope() {
                // GIVEN
                let mut config = Config::new(0, 3, 0);
                config.max_append_size = 100;
                config.chunk_size = 200;

                // WHEN
                let size = config.max_message_size();

                // THEN
                assert_eq!(size, 200 + 64 * 1024);
            }
        }

        mod quorum {
            use super::*;

            #[test]
            fn quorum_should_be_a_majority() {
                // GIVEN
                let sizes = [(1, 1), (2, 2), (3, 2), (4, 3), (5, 3)];

                for (size, quorum) in sizes {
                    // WHEN
                    let result = Config::new(0, size, 0).quorum();

                    // THEN
                    assert_eq!(result, quorum);
                }
            }
        }

        mod election_delay {
            use super::*;

            #[test]
            fn election_delay_should_grow_with_the_index() {
                // GIVEN
                let config = Config::new(2, 3, 0);

                // WHEN
                let delay = config.election_delay();

                // THEN
                assert_eq!(delay, Duration::from_millis(5000));
            }
        }

        mod retry_delay {
            use super::*;

            #[test]
            fn retry_delay_should_grow_with_the_index() {
                // GIVEN
                let config = Config::new(1, 3, 0);

                // WHEN
                let delay = config.retry_delay();

                // THEN
                assert_eq!(delay, Duration::from_millis(2000));
            }
        }
    }
}
