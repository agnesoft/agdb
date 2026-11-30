use std::time::Instant;
use std::time::SystemTime;

/// Enabled by the `env` feature flag.
///
/// Abstract clock interface: the wall clock ([`now`](Self::now)) and the
/// monotonic clock ([`instant`](Self::instant)).
///
/// A clock is a cheap handle, clones of it read the same time, so code can
/// keep its own clone, e.g. a state machine taking `P::Clock`.
///
/// The two provided implementations are [`ClockImpl`] (the clocks of the OS)
/// and [`TestClock`](crate::TestClock) (time moves only when a test moves it,
/// behind the `testing` feature).
///
/// # Examples
///
/// ```rust
/// use agplatform::{Clock, Platform};
///
/// fn elapsed(platform: &impl Platform, start: std::time::Instant) -> std::time::Duration {
///     platform.clock().instant().duration_since(start)
/// }
///
/// let platform = agplatform::platform();
/// let start = platform.clock().instant();
/// assert!(elapsed(&platform, start) < std::time::Duration::from_secs(60));
/// ```
pub trait Clock: Clone + Send + Sync {
    /// Returns the current point of the monotonic clock, like
    /// [`Instant::now`]. Measure durations with
    /// [`Instant::duration_since`] against another instant of the same
    /// clock, not with [`Instant::elapsed`], which reads the OS clock.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, Platform};
    ///
    /// let platform = agplatform::platform();
    /// let start = platform.clock().instant();
    /// assert!(platform.clock().instant() >= start);
    /// ```
    fn instant(&self) -> Instant;

    /// Returns the current time of the wall clock, like [`SystemTime::now`].
    /// It can go backwards, e.g. when the OS clock is adjusted.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, Platform};
    ///
    /// let platform = agplatform::platform();
    /// assert!(platform.clock().now() > std::time::SystemTime::UNIX_EPOCH);
    /// ```
    fn now(&self) -> SystemTime;
}

/// Enabled by the `env` feature flag.
///
/// The production [`Clock`]: the clocks of the OS, [`Instant::now`] and
/// [`SystemTime::now`].
///
/// # Examples
///
/// ```rust
/// use agplatform::{Clock, ClockImpl};
///
/// let clock = ClockImpl;
/// assert!(clock.now() > std::time::SystemTime::UNIX_EPOCH);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct ClockImpl;

impl Clock for ClockImpl {
    fn instant(&self) -> Instant {
        Instant::now()
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Duration;

    /// The contract cases of [`Clock`].
    pub(crate) mod clock {
        use super::*;

        pub(crate) mod instant {
            use super::*;

            pub(crate) fn instant_should_not_go_backwards(clock: &impl Clock) {
                let first = clock.instant();

                let second = clock.instant();

                assert!(second >= first);
            }

            /// `advance` moves the time of `clock` by at least the given
            /// duration.
            pub(crate) fn instant_of_clone_should_move_with_clock(
                clock: &impl Clock,
                advance: impl Fn(Duration),
            ) {
                let clone = clock.clone();
                let start = clock.instant();

                advance(Duration::from_millis(5));

                assert!(clone.instant() >= start + Duration::from_millis(5));
            }
        }

        pub(crate) mod now {
            use super::*;

            /// `advance` moves the time of `clock` by at least the given
            /// duration.
            pub(crate) fn now_of_clone_should_move_with_clock(
                clock: &impl Clock,
                advance: impl Fn(Duration),
            ) {
                let clone = clock.clone();
                let start = clock.now();

                advance(Duration::from_millis(5));

                assert!(clone.now() >= start + Duration::from_millis(5));
            }
        }
    }

    mod clock_impl {
        use super::*;

        mod clock {
            use super::*;

            mod instant {
                use super::*;

                #[test]
                fn instant_should_not_go_backwards() {
                    crate::clock::tests::clock::instant::instant_should_not_go_backwards(
                        &ClockImpl,
                    );
                }

                #[test]
                fn instant_of_clone_should_move_with_clock() {
                    crate::clock::tests::clock::instant::instant_of_clone_should_move_with_clock(
                        &ClockImpl,
                        std::thread::sleep,
                    );
                }

                #[test]
                fn instant_should_return_os_monotonic_clock() {
                    let before = Instant::now();

                    let instant = ClockImpl.instant();

                    assert!(instant >= before);
                    assert!(Instant::now() >= instant);
                }
            }

            mod now {
                use super::*;

                #[test]
                fn now_of_clone_should_move_with_clock() {
                    crate::clock::tests::clock::now::now_of_clone_should_move_with_clock(
                        &ClockImpl,
                        std::thread::sleep,
                    );
                }

                #[test]
                fn now_should_return_os_wall_clock() {
                    let before = SystemTime::now();

                    let now = ClockImpl.now();

                    assert!(now >= before);
                    assert!(SystemTime::now() >= now);
                }
            }
        }
    }
}
