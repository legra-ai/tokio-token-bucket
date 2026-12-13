#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::time::Duration;

use tokio::time::Instant;

/// A rate limiter: it caps how many operations may start per second.
///
/// The bucket holds permits. It starts full, at its burst capacity. Each
/// call to [`acquire`](Self::acquire) takes one permit, and permits come back
/// one at a time at the configured rate, never beyond the capacity. When the
/// bucket is empty, [`acquire`](Self::acquire) waits for the next permit
/// instead of failing.
///
/// Over any period of `t` seconds, at most `burst + rate × t` calls to
/// [`acquire`](Self::acquire) return.
///
/// The bucket stores only its counters and timestamps. It keeps no queue,
/// spawns no task and never holds the caller's work.
///
/// # Examples
///
/// ```
/// use std::num::NonZeroU32;
///
/// use tokio_token_bucket::TokenBucket;
///
/// # #[tokio::main(flavor = "current_thread", start_paused = true)]
/// # async fn main() {
/// // At most 5 operations per second.
/// let rate = NonZeroU32::new(5).expect("the rate is not zero");
/// let mut bucket = TokenBucket::new(rate);
///
/// for _ in 0..10 {
///     bucket.acquire().await;
///     // Start one operation here.
/// }
/// # }
/// ```
pub struct TokenBucket {
    capacity: u32,
    refill_interval: Duration,
    tokens: u32,
    last_refill: Instant,
}

impl TokenBucket {
    /// Creates a bucket that allows `permits_per_second` operations per
    /// second, with a burst capacity equal to that rate.
    ///
    /// The bucket starts full. A rate of four permits per second therefore
    /// lets four calls to [`acquire`](Self::acquire) return at once, and then
    /// lets one more return every 250 milliseconds.
    ///
    /// Use [`with_burst`](Self::with_burst) to allow a smaller or larger
    /// burst than the rate.
    #[must_use]
    pub fn new(permits_per_second: NonZeroU32) -> Self {
        Self::with_burst(permits_per_second, permits_per_second)
    }

    /// Creates a bucket whose rate and burst capacity are set separately.
    ///
    /// `permits_per_second` is the steady pace: one permit comes back every
    /// `1 / permits_per_second` seconds. `burst_capacity` is the size of the
    /// bucket: the most permits it can hold, and so the most operations that
    /// can start at the same instant. The bucket starts full.
    ///
    /// A burst capacity of 1 spaces operations evenly with no burst at all.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroU32;
    ///
    /// use tokio_token_bucket::TokenBucket;
    ///
    /// // A steady 10 per second, but never more than 3 at the same instant.
    /// let bucket = TokenBucket::with_burst(
    ///     NonZeroU32::new(10).expect("the rate is not zero"),
    ///     NonZeroU32::new(3).expect("the burst is not zero"),
    /// );
    /// # drop(bucket);
    /// ```
    #[must_use]
    pub fn with_burst(permits_per_second: NonZeroU32, burst_capacity: NonZeroU32) -> Self {
        let rate = u64::from(permits_per_second.get());
        let interval_nanos = (1_000_000_000 / rate).max(1);
        Self {
            capacity: burst_capacity.get(),
            refill_interval: Duration::from_nanos(interval_nanos),
            tokens: burst_capacity.get(),
            last_refill: Instant::now(),
        }
    }

    /// Takes one permit, waiting for it when the bucket is empty.
    ///
    /// Returns at once while a permit is available. Otherwise it sleeps until
    /// the next permit comes back and then takes it. Call it immediately
    /// before starting each operation that the limit applies to.
    ///
    /// Time is measured with Tokio's clock, so a paused test clock moved with
    /// `tokio::time::advance` refills the bucket.
    ///
    /// The future allocates nothing and queues nothing.
    ///
    /// # Cancel safety
    ///
    /// This method is cancel safe. The permit is taken only at the moment the
    /// future completes, so dropping it while it waits (in `tokio::select!`
    /// or under `tokio::time::timeout`) spends no permit.
    pub async fn acquire(&mut self) {
        loop {
            let now = Instant::now();
            self.refill(now);
            if self.tokens > 0 {
                self.tokens -= 1;
                return;
            }

            tokio::time::sleep(self.time_until_next_token(now)).await;
        }
    }

    fn refill(&mut self, now: Instant) {
        if self.tokens >= self.capacity {
            // A full bucket earns no credit: the next permit is due one whole
            // interval after the bucket stops being full.
            self.last_refill = now;
            return;
        }

        let elapsed = now.duration_since(self.last_refill);
        let interval_nanos = self.refill_interval.as_nanos();
        let elapsed_intervals = elapsed.as_nanos() / interval_nanos;
        if elapsed_intervals == 0 {
            return;
        }

        let missing = u128::from(self.capacity - self.tokens);
        let added = elapsed_intervals.min(missing);
        self.tokens += u32::try_from(added).expect("refill cannot exceed bucket capacity");

        if added == missing {
            self.last_refill = now;
        } else {
            let elapsed_nanos = interval_nanos.saturating_mul(added);
            let elapsed_duration = Duration::from_nanos(
                u64::try_from(elapsed_nanos).expect("refill duration must fit in a Duration"),
            );
            self.last_refill += elapsed_duration;
        }
    }

    fn time_until_next_token(&self, now: Instant) -> Duration {
        let elapsed = now.duration_since(self.last_refill);
        let remainder_nanos = elapsed.as_nanos() % self.refill_interval.as_nanos();
        let wait_nanos = self.refill_interval.as_nanos() - remainder_nanos;
        Duration::from_nanos(
            u64::try_from(wait_nanos).expect("refill interval must fit in a Duration"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::TokenBucket;
    use std::num::NonZeroU32;
    use std::time::Duration;

    fn non_zero(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).expect("test rate must be non-zero")
    }

    #[tokio::test(start_paused = true)]
    async fn starts_with_burst_capacity() {
        let mut bucket = TokenBucket::with_burst(non_zero(4), non_zero(2));

        bucket.acquire().await;
        bucket.acquire().await;

        let mut pending = Box::pin(bucket.acquire());
        assert!(
            tokio::time::timeout(Duration::ZERO, &mut pending)
                .await
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn refills_at_the_configured_rate() {
        let mut bucket = TokenBucket::with_burst(non_zero(4), non_zero(1));
        bucket.acquire().await;

        let mut pending = Box::pin(bucket.acquire());
        tokio::time::advance(Duration::from_millis(249)).await;
        assert!(
            tokio::time::timeout(Duration::ZERO, &mut pending)
                .await
                .is_err()
        );

        tokio::time::advance(Duration::from_millis(1)).await;
        pending.await;
    }

    #[tokio::test(start_paused = true)]
    async fn excess_elapsed_time_does_not_exceed_burst_capacity() {
        let mut bucket = TokenBucket::with_burst(non_zero(2), non_zero(2));
        bucket.acquire().await;
        bucket.acquire().await;
        tokio::time::advance(Duration::from_secs(10)).await;

        bucket.acquire().await;
        bucket.acquire().await;

        let mut pending = Box::pin(bucket.acquire());
        assert!(
            tokio::time::timeout(Duration::ZERO, &mut pending)
                .await
                .is_err()
        );
    }
}
