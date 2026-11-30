#[cfg(feature = "tokio")]
use std::collections::HashMap;
#[cfg(feature = "tokio")]
use std::future::Future;
#[cfg(feature = "tokio")]
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
#[cfg(feature = "tokio")]
use std::task::Context;
#[cfg(feature = "tokio")]
use std::task::Poll;
#[cfg(feature = "tokio")]
use std::task::Waker;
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
/// With the `tokio` feature its timers ([`Clock::sleep`] and the like) work
/// on any async runtime and complete only when [`advance`](Self::advance)
/// reaches their deadline. [`sleepers`](Self::sleepers) tells a test when
/// the code under test waits on the clock.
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
    #[cfg(feature = "tokio")]
    sleepers: HashMap<u64, (Instant, Waker)>,
    #[cfg(feature = "tokio")]
    next_sleeper: u64,
}

/// [internal] A sleep of a [`TestClock`], registered with its waker while
/// pending and removed when woken or dropped.
#[cfg(feature = "tokio")]
struct Sleep {
    clock: TestClock,
    deadline: Instant,
    id: Option<u64>,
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
            #[cfg(feature = "tokio")]
            sleepers: HashMap::new(),
            #[cfg(feature = "tokio")]
            next_sleeper: 0,
        })))
    }

    /// Moves both clocks forward by `duration` and, with the `tokio`
    /// feature, wakes the sleeps whose deadline it reaches.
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
        #[cfg(feature = "tokio")]
        {
            let instant = time.instant;
            let mut woken = Vec::new();
            time.sleepers.retain(|_, (deadline, waker)| {
                let due = *deadline <= instant;
                if due {
                    woken.push(waker.clone());
                }
                !due
            });
            drop(time);
            woken.into_iter().for_each(Waker::wake);
        }
    }

    /// Enabled by the `tokio` feature flag.
    ///
    /// Returns the number of sleeps waiting for the clock, i.e. polled and
    /// not yet reached by [`advance`](Self::advance). A test waits for it
    /// before advancing, so that the code under test sleeps first.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, TestClock};
    /// use std::time::Duration;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let clock = TestClock::new();
    /// let sleeper = clock.clone();
    /// let sleep = tokio::spawn(async move { sleeper.sleep(Duration::from_secs(60)).await });
    /// while clock.sleepers() == 0 {
    ///     tokio::task::yield_now().await;
    /// }
    /// clock.advance(Duration::from_secs(60));
    /// sleep.await.unwrap();
    /// assert_eq!(clock.sleepers(), 0);
    /// # });
    /// ```
    #[cfg(feature = "tokio")]
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers.len()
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

    /// Completes when [`TestClock::advance`] reaches `deadline`, on any
    /// async runtime.
    ///
    /// See [`crate::Clock::sleep_until`].
    #[cfg(feature = "tokio")]
    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + 'static {
        Sleep {
            clock: self.clone(),
            deadline,
            id: None,
        }
    }
}

#[cfg(feature = "tokio")]
impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let clock = self.clock.clone();
        let mut time = clock.lock();

        if time.instant >= self.deadline {
            if let Some(id) = self.id.take() {
                time.sleepers.remove(&id);
            }
            return Poll::Ready(());
        }

        let id = match self.id {
            Some(id) => id,
            None => {
                let id = time.next_sleeper;
                time.next_sleeper += 1;
                self.id = Some(id);
                id
            }
        };
        time.sleepers
            .insert(id, (self.deadline, cx.waker().clone()));
        Poll::Pending
    }
}

#[cfg(feature = "tokio")]
impl Drop for Sleep {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.clock.lock().sleepers.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "tokio")]
    use std::sync::atomic::AtomicUsize;
    #[cfg(feature = "tokio")]
    use std::sync::atomic::Ordering;
    #[cfg(feature = "tokio")]
    use std::task::Wake;

    #[cfg(feature = "tokio")]
    struct Counter(AtomicUsize);

    #[cfg(feature = "tokio")]
    impl Counter {
        fn new() -> (Arc<Self>, Waker) {
            let counter = Arc::new(Self(AtomicUsize::new(0)));
            (counter.clone(), Waker::from(counter))
        }

        fn waker() -> Waker {
            Self::new().1
        }

        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[cfg(feature = "tokio")]
    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[cfg(feature = "tokio")]
    type BoxedSleep = Pin<Box<dyn Future<Output = ()> + Send>>;

    #[cfg(feature = "tokio")]
    fn poll(sleep: &mut BoxedSleep, waker: &Waker) -> Poll<()> {
        sleep.as_mut().poll(&mut Context::from_waker(waker))
    }

    #[cfg(feature = "tokio")]
    fn pending_sleep_with(clock: &TestClock, duration: Duration, waker: &Waker) -> BoxedSleep {
        let mut sleep: BoxedSleep = Box::pin(clock.sleep(duration));
        assert!(poll(&mut sleep, waker).is_pending());
        sleep
    }

    #[cfg(feature = "tokio")]
    fn pending_sleep(clock: &TestClock, duration: Duration) -> BoxedSleep {
        pending_sleep_with(clock, duration, &Counter::waker())
    }

    /// Advances `clock` in a task of the current-thread runtime, which runs
    /// only once the caller waits, i.e. after its sleep is registered.
    #[cfg(feature = "tokio")]
    fn advance_after_yield(clock: &TestClock) -> impl Fn(Duration) {
        let clock = clock.clone();
        move |duration| {
            let clock = clock.clone();
            tokio::spawn(async move { clock.advance(duration) });
        }
    }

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

            #[cfg(feature = "tokio")]
            mod sleep {
                use super::*;
                use crate::clock::tests::block_on;
                use crate::clock::tests::clock::sleep;

                #[test]
                fn sleep_should_complete_after_duration() {
                    let clock = TestClock::new();
                    block_on(sleep::sleep_should_complete_after_duration(
                        &clock,
                        advance_after_yield(&clock),
                    ));
                }

                #[test]
                fn sleep_zero_should_complete() {
                    block_on(sleep::sleep_zero_should_complete(&TestClock::new()));
                }

                #[test]
                fn sleep_too_long_should_not_panic() {
                    block_on(sleep::sleep_too_long_should_not_panic(&TestClock::new()));
                }
            }

            #[cfg(feature = "tokio")]
            mod sleep_until {
                use super::*;
                use crate::clock::tests::block_on;
                use crate::clock::tests::clock::sleep_until;

                #[test]
                fn sleep_until_should_complete_at_deadline() {
                    let clock = TestClock::new();
                    block_on(sleep_until::sleep_until_should_complete_at_deadline(
                        &clock,
                        advance_after_yield(&clock),
                    ));
                }

                #[test]
                fn sleep_until_passed_deadline_should_complete() {
                    block_on(sleep_until::sleep_until_passed_deadline_should_complete(
                        &TestClock::new(),
                    ));
                }

                #[test]
                fn sleep_until_should_wait_for_advance() {
                    let clock = TestClock::new();
                    let mut sleep: BoxedSleep =
                        Box::pin(clock.sleep_until(clock.instant() + Duration::from_secs(1)));

                    let result = poll(&mut sleep, &Counter::waker());

                    assert!(result.is_pending());
                    assert_eq!(clock.sleepers(), 1);
                }

                #[test]
                fn sleep_until_should_wake_when_advance_reaches_deadline() {
                    let clock = TestClock::new();
                    let (counter, waker) = Counter::new();
                    let mut sleep = pending_sleep_with(&clock, Duration::from_secs(1), &waker);

                    clock.advance(Duration::from_secs(1));

                    assert_eq!(counter.count(), 1);
                    assert_eq!(clock.sleepers(), 0);
                    assert!(poll(&mut sleep, &waker).is_ready());
                }

                #[test]
                fn sleep_until_should_keep_sleeping_short_of_deadline() {
                    let clock = TestClock::new();
                    let (counter, waker) = Counter::new();
                    let mut sleep = pending_sleep_with(&clock, Duration::from_secs(1), &waker);

                    clock.advance(Duration::from_millis(999));

                    assert_eq!(counter.count(), 0);
                    assert_eq!(clock.sleepers(), 1);
                    assert!(poll(&mut sleep, &waker).is_pending());
                }

                #[test]
                fn sleep_until_should_wake_only_reached_sleeps() {
                    let clock = TestClock::new();
                    let (short_counter, short_waker) = Counter::new();
                    let (long_counter, long_waker) = Counter::new();
                    let _short = pending_sleep_with(&clock, Duration::from_secs(1), &short_waker);
                    let _long = pending_sleep_with(&clock, Duration::from_secs(2), &long_waker);

                    clock.advance(Duration::from_secs(1));

                    assert_eq!(short_counter.count(), 1);
                    assert_eq!(long_counter.count(), 0);
                    assert_eq!(clock.sleepers(), 1);
                }

                #[test]
                fn sleep_until_polled_again_should_wake_the_last_waker_once() {
                    let clock = TestClock::new();
                    let (first_counter, first_waker) = Counter::new();
                    let (second_counter, second_waker) = Counter::new();
                    let mut sleep =
                        pending_sleep_with(&clock, Duration::from_secs(1), &first_waker);
                    assert!(poll(&mut sleep, &second_waker).is_pending());

                    clock.advance(Duration::from_secs(1));

                    assert_eq!(clock.sleepers(), 0);
                    assert_eq!(first_counter.count(), 0);
                    assert_eq!(second_counter.count(), 1);
                }

                #[test]
                fn sleep_until_dropped_should_stop_waiting() {
                    let clock = TestClock::new();
                    let sleep = pending_sleep(&clock, Duration::from_secs(1));

                    drop(sleep);

                    assert_eq!(clock.sleepers(), 0);
                }

                #[test]
                fn sleep_until_should_ignore_set_now() {
                    let clock = TestClock::new();
                    let (counter, waker) = Counter::new();
                    let mut sleep = pending_sleep_with(&clock, Duration::from_secs(1), &waker);

                    clock.set_now(SystemTime::UNIX_EPOCH + Duration::from_secs(3600));

                    assert_eq!(counter.count(), 0);
                    assert!(poll(&mut sleep, &waker).is_pending());
                }

                #[test]
                fn sleep_until_of_clone_should_wake_with_clock() {
                    let clock = TestClock::new();
                    let (counter, waker) = Counter::new();
                    let _sleep = pending_sleep_with(&clock.clone(), Duration::from_secs(1), &waker);

                    clock.advance(Duration::from_secs(1));

                    assert_eq!(counter.count(), 1);
                }

                #[test]
                fn sleep_until_should_wake_a_runtime_task() {
                    let clock = TestClock::new();
                    let sleeper = clock.clone();

                    crate::clock::tests::block_on(async move {
                        let sleep = tokio::spawn(async move {
                            sleeper.sleep(Duration::from_secs(60)).await;
                            sleeper.instant()
                        });
                        while clock.sleepers() == 0 {
                            tokio::task::yield_now().await;
                        }
                        let start = clock.instant();

                        clock.advance(Duration::from_secs(60));

                        assert_eq!(sleep.await.unwrap(), start + Duration::from_secs(60));
                    });
                }
            }

            #[cfg(feature = "tokio")]
            mod timeout {
                use super::*;
                use crate::clock::tests::block_on;
                use crate::clock::tests::clock::timeout;

                #[test]
                fn timeout_ready_future_should_return_output() {
                    block_on(timeout::timeout_ready_future_should_return_output(
                        &TestClock::new(),
                    ));
                }

                #[test]
                fn timeout_pending_future_should_return_none_after_duration() {
                    let clock = TestClock::new();
                    block_on(
                        timeout::timeout_pending_future_should_return_none_after_duration(
                            &clock,
                            advance_after_yield(&clock),
                        ),
                    );
                }

                #[test]
                fn timeout_future_ready_later_should_return_output() {
                    block_on(timeout::timeout_future_ready_later_should_return_output(
                        &TestClock::new(),
                    ));
                }
            }
        }

        #[cfg(feature = "tokio")]
        mod sleepers {
            use super::*;

            #[test]
            fn sleepers_should_count_pending_sleeps() {
                let clock = TestClock::new();
                let mut first = pending_sleep(&clock, Duration::from_secs(1));
                let mut second = pending_sleep(&clock, Duration::from_secs(2));

                let sleepers = clock.clone().sleepers();

                assert_eq!(sleepers, 2);
                assert!(poll(&mut first, &Counter::waker()).is_pending());
                assert!(poll(&mut second, &Counter::waker()).is_pending());
            }

            #[test]
            fn sleepers_should_not_count_unpolled_sleeps() {
                let clock = TestClock::new();
                let _sleep = clock.sleep(Duration::from_secs(1));

                let sleepers = clock.sleepers();

                assert_eq!(sleepers, 0);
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
