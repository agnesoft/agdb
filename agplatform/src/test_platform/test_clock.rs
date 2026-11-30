use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use crate::Clock;

/// Enabled by the `testing` feature flag.
///
/// A [`Clock`] for tests whose time moves only when the test moves it, with
/// [`advance`](Self::advance) (both clocks) or [`set_now`](Self::set_now)
/// (the wall clock, also backwards). A new clock is at
/// [`SystemTime::UNIX_EPOCH`], its monotonic clock at the [`Instant`] of its
/// creation.
///
/// Clones share the time, so a test keeps a clone to move the time of the
/// platform it passes on.
///
/// # Examples
///
/// ```rust
/// use agplatform::{Clock, TestClock};
/// use std::time::{Duration, SystemTime};
///
/// let clock = TestClock::new();
/// let shared = clock.clone();
/// let start = clock.instant();
///
/// shared.advance(Duration::from_secs(3));
///
/// assert_eq!(clock.instant().duration_since(start), Duration::from_secs(3));
/// assert_eq!(clock.now(), SystemTime::UNIX_EPOCH + Duration::from_secs(3));
/// ```
#[derive(Clone)]
pub struct TestClock(Arc<Mutex<Time>>);

/// [internal]
struct Time {
    instant: Instant,
    now: SystemTime,
}

impl TestClock {
    /// Creates a clock at [`SystemTime::UNIX_EPOCH`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, TestClock};
    ///
    /// assert_eq!(TestClock::new().now(), std::time::SystemTime::UNIX_EPOCH);
    /// ```
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Time {
            instant: Instant::now(),
            now: SystemTime::UNIX_EPOCH,
        })))
    }

    /// Moves both clocks forward by `duration`.
    ///
    /// # Panics
    ///
    /// If either clock would overflow.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, TestClock};
    /// use std::time::Duration;
    ///
    /// let clock = TestClock::new();
    /// let start = clock.instant();
    /// clock.advance(Duration::from_millis(10));
    /// assert_eq!(clock.instant() - start, Duration::from_millis(10));
    /// ```
    pub fn advance(&self, duration: Duration) {
        let mut time = self.lock();
        time.instant += duration;
        time.now += duration;
    }

    /// Sets the wall clock to `now`, also backwards, leaving the monotonic
    /// clock unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, TestClock};
    /// use std::time::{Duration, SystemTime};
    ///
    /// let clock = TestClock::new();
    /// let start = clock.instant();
    /// clock.set_now(SystemTime::UNIX_EPOCH - Duration::from_secs(1));
    /// assert_eq!(clock.now(), SystemTime::UNIX_EPOCH - Duration::from_secs(1));
    /// assert_eq!(clock.instant(), start);
    /// ```
    pub fn set_now(&self, now: SystemTime) {
        self.lock().now = now;
    }

    fn lock(&self) -> MutexGuard<'_, Time> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Clock for TestClock {
    /// Returns the monotonic time of the test clock.
    ///
    /// See [`crate::Clock::instant`].
    fn instant(&self) -> Instant {
        self.lock().instant
    }

    /// Returns the wall time of the test clock.
    ///
    /// See [`crate::Clock::now`].
    fn now(&self) -> SystemTime {
        self.lock().now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod test_clock {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_start_at_unix_epoch() {
                let before = Instant::now();

                let clock = TestClock::new();

                assert_eq!(clock.now(), SystemTime::UNIX_EPOCH);
                assert!(clock.instant() >= before);
            }
        }

        mod advance {
            use super::*;

            #[test]
            fn advance_should_move_both_clocks() {
                let clock = TestClock::new();
                let start = clock.instant();

                clock.advance(Duration::from_millis(1500));

                assert_eq!(clock.instant() - start, Duration::from_millis(1500));
                assert_eq!(
                    clock.now(),
                    SystemTime::UNIX_EPOCH + Duration::from_millis(1500)
                );
            }

            #[test]
            fn advance_should_add_up() {
                let clock = TestClock::new();
                let start = clock.instant();

                clock.advance(Duration::from_secs(1));
                clock.advance(Duration::from_secs(2));

                assert_eq!(clock.instant() - start, Duration::from_secs(3));
                assert_eq!(clock.now(), SystemTime::UNIX_EPOCH + Duration::from_secs(3));
            }
        }

        mod set_now {
            use super::*;

            #[test]
            fn set_now_should_set_wall_clock_only() {
                let clock = TestClock::new();
                let start = clock.instant();
                let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);

                clock.set_now(now);

                assert_eq!(clock.now(), now);
                assert_eq!(clock.instant(), start);
            }

            #[test]
            fn set_now_backwards_should_go_back() {
                let clock = TestClock::new();
                let past = SystemTime::UNIX_EPOCH - Duration::from_secs(1);

                clock.set_now(past);

                assert_eq!(clock.now(), past);
            }
        }

        mod clock {
            use super::*;

            mod instant {
                use super::*;

                #[test]
                fn instant_should_not_go_backwards() {
                    crate::clock::tests::clock::instant::instant_should_not_go_backwards(
                        &TestClock::new(),
                    );
                }

                #[test]
                fn instant_of_clone_should_move_with_clock() {
                    let clock = TestClock::new();
                    let handle = clock.clone();

                    crate::clock::tests::clock::instant::instant_of_clone_should_move_with_clock(
                        &clock,
                        |d| handle.advance(d),
                    );
                }

                #[test]
                fn instant_should_not_move_by_itself() {
                    let clock = TestClock::new();
                    let first = clock.instant();

                    std::thread::sleep(Duration::from_millis(2));

                    assert_eq!(clock.instant(), first);
                }
            }

            mod now {
                use super::*;

                #[test]
                fn now_of_clone_should_move_with_clock() {
                    let clock = TestClock::new();
                    let handle = clock.clone();

                    crate::clock::tests::clock::now::now_of_clone_should_move_with_clock(
                        &clock,
                        |d| handle.advance(d),
                    );
                }

                #[test]
                fn now_should_not_move_by_itself() {
                    let clock = TestClock::new();

                    std::thread::sleep(Duration::from_millis(2));

                    assert_eq!(clock.now(), SystemTime::UNIX_EPOCH);
                }
            }
        }

        mod lock {
            use super::*;

            #[test]
            fn lock_poisoned_should_still_read_time() {
                let clock = TestClock::new();
                let handle = clock.clone();
                std::thread::spawn(move || {
                    let _guard = handle.0.lock().unwrap();
                    panic!("poison");
                })
                .join()
                .unwrap_err();

                clock.advance(Duration::from_secs(1));

                assert_eq!(clock.now(), SystemTime::UNIX_EPOCH + Duration::from_secs(1));
            }
        }
    }
}
