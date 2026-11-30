#[cfg(feature = "tokio")]
use std::future::Future;
#[cfg(feature = "tokio")]
use std::task::Poll;
#[cfg(feature = "tokio")]
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

/// [internal] The deadline of a sleep too long for [`Instant`], about 30
/// years, the same as tokio.
#[cfg(feature = "tokio")]
const FAR_FUTURE: Duration = Duration::from_secs(86_400 * 365 * 30);

/// Enabled by the `env` feature flag.
///
/// Abstract clock interface: the wall clock ([`now`](Self::now)), the
/// monotonic clock ([`instant`](Self::instant)) and, with the `tokio`
/// feature, timers on the monotonic clock ([`sleep`](Self::sleep),
/// [`sleep_until`](Self::sleep_until) and [`timeout`](Self::timeout)).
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

    /// Enabled by the `tokio` feature flag.
    ///
    /// Waits until the monotonic clock reaches `deadline`, like
    /// `tokio::time::sleep_until`. A deadline that has passed completes at
    /// once.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, Platform};
    /// use std::time::Duration;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let platform = agplatform::platform();
    /// let deadline = platform.clock().instant() + Duration::from_millis(1);
    /// platform.clock().sleep_until(deadline).await;
    /// assert!(platform.clock().instant() >= deadline);
    /// # });
    /// ```
    #[cfg(feature = "tokio")]
    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + 'static;

    /// Enabled by the `tokio` feature flag.
    ///
    /// Waits for `duration` of the monotonic clock, like `tokio::time::sleep`.
    /// The deadline is taken when called, not when first awaited. A duration
    /// too long for [`Instant`] waits about 30 years.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, Platform};
    /// use std::time::Duration;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let platform = agplatform::platform();
    /// let start = platform.clock().instant();
    /// platform.clock().sleep(Duration::from_millis(1)).await;
    /// assert!(platform.clock().instant().duration_since(start) >= Duration::from_millis(1));
    /// # });
    /// ```
    #[cfg(feature = "tokio")]
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'static {
        let now = self.instant();
        self.sleep_until(
            now.checked_add(duration)
                .unwrap_or_else(|| now + FAR_FUTURE),
        )
    }

    /// Enabled by the `tokio` feature flag.
    ///
    /// Runs `future` for at most `duration` of the monotonic clock, like
    /// `tokio::time::timeout`. Returns its output, or [`None`] when the time
    /// ran out first; `future` is then dropped. A future that is ready is
    /// not timed out, even with a zero duration.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use agplatform::{Clock, Platform};
    /// use std::time::Duration;
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let clock = agplatform::platform().clock().clone();
    /// assert_eq!(clock.timeout(Duration::ZERO, async { 42 }).await, Some(42));
    /// assert_eq!(
    ///     clock.timeout(Duration::from_millis(1), std::future::pending::<()>()).await,
    ///     None
    /// );
    /// # });
    /// ```
    #[cfg(feature = "tokio")]
    fn timeout<F: Future + Send>(
        &self,
        duration: Duration,
        future: F,
    ) -> impl Future<Output = Option<F::Output>> + Send {
        let sleep = self.sleep(duration);

        async move {
            let mut future = std::pin::pin!(future);
            let mut sleep = std::pin::pin!(sleep);

            std::future::poll_fn(|cx| {
                if let Poll::Ready(output) = future.as_mut().poll(cx) {
                    return Poll::Ready(Some(output));
                }

                sleep.as_mut().poll(cx).map(|()| None)
            })
            .await
        }
    }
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

    /// Sleeps on the timer of the current tokio runtime.
    ///
    /// # Panics
    ///
    /// When awaited outside a tokio runtime with the time driver enabled.
    ///
    /// See [`crate::Clock::sleep_until`].
    #[cfg(feature = "tokio")]
    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + 'static {
        tokio::time::sleep_until(deadline.into())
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

        /// `advance` moves the time of `clock` by at least the given
        /// duration once a sleep waits for it, without blocking.
        #[cfg(feature = "tokio")]
        pub(crate) mod sleep {
            use super::*;

            pub(crate) async fn sleep_should_complete_after_duration(
                clock: &impl Clock,
                advance: impl Fn(Duration),
            ) {
                let start = clock.instant();

                advance(Duration::from_millis(5));
                clock.sleep(Duration::from_millis(5)).await;

                assert!(clock.instant().duration_since(start) >= Duration::from_millis(5));
            }

            pub(crate) async fn sleep_zero_should_complete(clock: &impl Clock) {
                let start = clock.instant();

                clock.sleep(Duration::ZERO).await;

                assert!(clock.instant() >= start);
            }

            pub(crate) async fn sleep_too_long_should_not_panic(clock: &impl Clock) {
                let sleep = clock.sleep(Duration::MAX);

                let result = clock.timeout(Duration::ZERO, sleep).await;

                assert_eq!(result, None);
            }
        }

        #[cfg(feature = "tokio")]
        pub(crate) mod sleep_until {
            use super::*;

            pub(crate) async fn sleep_until_should_complete_at_deadline(
                clock: &impl Clock,
                advance: impl Fn(Duration),
            ) {
                let deadline = clock.instant() + Duration::from_millis(5);

                advance(Duration::from_millis(5));
                clock.sleep_until(deadline).await;

                assert!(clock.instant() >= deadline);
            }

            pub(crate) async fn sleep_until_passed_deadline_should_complete(clock: &impl Clock) {
                let deadline = clock.instant();

                clock.sleep_until(deadline).await;

                assert!(clock.instant() >= deadline);
            }
        }

        #[cfg(feature = "tokio")]
        pub(crate) mod timeout {
            use super::*;

            pub(crate) async fn timeout_ready_future_should_return_output(clock: &impl Clock) {
                let result = clock.timeout(Duration::ZERO, async { 42 }).await;

                assert_eq!(result, Some(42));
            }

            pub(crate) async fn timeout_pending_future_should_return_none_after_duration(
                clock: &impl Clock,
                advance: impl Fn(Duration),
            ) {
                let start = clock.instant();

                advance(Duration::from_millis(5));
                let result = clock
                    .timeout(Duration::from_millis(5), std::future::pending::<()>())
                    .await;

                assert_eq!(result, None);
                assert!(clock.instant().duration_since(start) >= Duration::from_millis(5));
            }

            pub(crate) async fn timeout_future_ready_later_should_return_output(
                clock: &impl Clock,
            ) {
                let (sender, receiver) = tokio::sync::oneshot::channel();
                tokio::spawn(async move {
                    tokio::task::yield_now().await;
                    sender.send(7).unwrap();
                });

                let result = clock.timeout(Duration::from_secs(3600), receiver).await;

                assert_eq!(result, Some(Ok(7)));
            }
        }
    }

    #[cfg(feature = "tokio")]
    pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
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

            #[cfg(feature = "tokio")]
            mod sleep {
                use super::*;
                use crate::clock::tests::block_on;
                use crate::clock::tests::clock::sleep;

                #[test]
                fn sleep_should_complete_after_duration() {
                    block_on(sleep::sleep_should_complete_after_duration(
                        &ClockImpl,
                        |_| {},
                    ));
                }

                #[test]
                fn sleep_zero_should_complete() {
                    block_on(sleep::sleep_zero_should_complete(&ClockImpl));
                }

                #[test]
                fn sleep_too_long_should_not_panic() {
                    block_on(sleep::sleep_too_long_should_not_panic(&ClockImpl));
                }
            }

            #[cfg(feature = "tokio")]
            mod sleep_until {
                use super::*;
                use crate::clock::tests::block_on;
                use crate::clock::tests::clock::sleep_until;

                #[test]
                fn sleep_until_should_complete_at_deadline() {
                    block_on(sleep_until::sleep_until_should_complete_at_deadline(
                        &ClockImpl,
                        |_| {},
                    ));
                }

                #[test]
                fn sleep_until_passed_deadline_should_complete() {
                    block_on(sleep_until::sleep_until_passed_deadline_should_complete(
                        &ClockImpl,
                    ));
                }

                #[test]
                #[should_panic]
                fn sleep_until_outside_runtime_should_panic() {
                    let mut sleep = std::pin::pin!(ClockImpl.sleep_until(Instant::now()));

                    let _ = sleep
                        .as_mut()
                        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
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
                        &ClockImpl,
                    ));
                }

                #[test]
                fn timeout_pending_future_should_return_none_after_duration() {
                    block_on(
                        timeout::timeout_pending_future_should_return_none_after_duration(
                            &ClockImpl,
                            |_| {},
                        ),
                    );
                }

                #[test]
                fn timeout_future_ready_later_should_return_output() {
                    block_on(timeout::timeout_future_ready_later_should_return_output(
                        &ClockImpl,
                    ));
                }
            }
        }
    }
}
