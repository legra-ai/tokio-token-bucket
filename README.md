# tokio-token-bucket

[![Crates.io](https://img.shields.io/crates/v/tokio-token-bucket.svg)](https://crates.io/crates/tokio-token-bucket)
[![Documentation](https://docs.rs/tokio-token-bucket/badge.svg)](https://docs.rs/tokio-token-bucket)
[![CI](https://github.com/legra-ai/tokio-token-bucket/actions/workflows/ci.yml/badge.svg)](https://github.com/legra-ai/tokio-token-bucket/actions/workflows/ci.yml)
[![License](https://img.shields.io/crates/l/tokio-token-bucket.svg)](https://github.com/legra-ai/tokio-token-bucket#license)

A small rate limiter for async Rust code that runs on [Tokio](https://tokio.rs).

It answers one question: **"may I start the next operation now?"** You tell it
how many operations per second are allowed. Before each operation you call
`acquire().await`. That call returns at once while you are under the limit,
and waits just long enough when you are over it. Nothing is rejected and
nothing is dropped: code that goes too fast is slowed down to the rate you set.

## When you need it

Use it whenever something must not happen more often than a known rate:

- calling an API that allows a fixed number of requests per second;
- probing, pinging or dialling many peers without flooding the network;
- retrying failed work without turning one failure into a storm of retries;
- running a background sweep (compaction, re-indexing, a crawl) that must
  leave capacity for foreground traffic.

## Quick start

```sh
cargo add tokio-token-bucket
```

```rust,no_run
use std::num::NonZeroU32;

use tokio_token_bucket::TokenBucket;

#[tokio::main]
async fn main() {
    // Allow 5 requests per second.
    let rate = NonZeroU32::new(5).expect("the rate is not zero");
    let mut bucket = TokenBucket::new(rate);

    for page in 1..=20 {
        // Returns at once while under the limit, otherwise waits for the
        // next permit.
        bucket.acquire().await;
        fetch(page).await;
    }
}

async fn fetch(page: u32) {
    println!("fetching page {page}");
}
```

The first 5 pages are fetched straight away. After that the loop fetches one
page every 200 milliseconds, so all 20 pages take about 3 seconds instead of
arriving at the server in one burst.

## How a token bucket works

Picture a bucket that holds **permits**:

1. The bucket has a fixed size, the **burst capacity**, and starts full.
2. Starting an operation takes one permit out of the bucket.
3. Permits are put back one at a time at a steady pace, the **rate**. At 4
   permits per second, one permit comes back every 250 milliseconds.
4. A full bucket stays full. Permits that would overflow are discarded, so
   idle time never builds up more than one bucket of credit.
5. When the bucket is empty, `acquire().await` waits until the next permit
   comes back.

The result is that short bursts go through without delay, while the long-run
pace can never exceed the rate. In numbers: over any period of `t` seconds, at
most `burst + rate × t` operations start.

For example, a bucket with a rate of 4 per second and a burst capacity of 2,
used by a loop that wants to go as fast as it can:

| Time    | What happens                                                |
| ------- | ----------------------------------------------------------- |
| 0 ms    | Operations 1 and 2 start at once; the bucket is now empty.  |
| 250 ms  | One permit is back; operation 3 starts.                     |
| 500 ms  | One permit is back; operation 4 starts.                     |
| …       | The loop is idle for one second; the bucket refills to 2.   |
| 1500 ms | Operations 5 and 6 start at once.                           |

## Choosing the rate and the burst

`TokenBucket::new(rate)` is the simple form. Its burst capacity equals the
rate, so a bucket of "10 per second" lets up to 10 operations start at once
and then settles at 10 per second.

`TokenBucket::with_burst(rate, burst)` sets the two separately:

```rust
use std::num::NonZeroU32;

use tokio_token_bucket::TokenBucket;

// A steady 10 per second, but never more than 3 at the same instant.
let mut bucket = TokenBucket::with_burst(
    NonZeroU32::new(10).expect("the rate is not zero"),
    NonZeroU32::new(3).expect("the burst is not zero"),
);
```

| You want                                         | Rate | Burst |
| ------------------------------------------------ | ---- | ----- |
| Evenly spaced operations, no bursts at all       | `n`  | `1`   |
| A steady pace that still absorbs small spikes    | `n`  | small |
| The plain "at most `n` per second" behaviour     | `n`  | `n`   |
| Long quiet periods followed by a large catch-up  | `n`  | large |

Both values are whole numbers of at least 1, which is why they are
`NonZeroU32`: a rate or a burst of zero would never let anything start.

## Waiting, timeouts and cancellation

`acquire().await` takes exactly one permit and has no error case. It either
returns immediately or sleeps until a permit is back.

Waiting is safe to cancel. A permit is only taken at the moment `acquire`
returns, so dropping the future while it waits costs nothing. That makes it
safe to use with `tokio::time::timeout` and inside `tokio::select!`:

```rust
use std::num::NonZeroU32;
use std::time::Duration;

use tokio_token_bucket::TokenBucket;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let rate = NonZeroU32::new(1).expect("the rate is not zero");
    let mut bucket = TokenBucket::new(rate);
    bucket.acquire().await; // takes the only permit

    // The next permit is one second away, so give up after 50 ms instead.
    let waited = tokio::time::timeout(Duration::from_millis(50), bucket.acquire()).await;
    assert!(waited.is_err(), "no permit within 50 ms, and none was spent");
}
```

The bucket measures time with Tokio's clock. In tests that pause time
(`#[tokio::test(start_paused = true)]`) it follows `tokio::time::advance`, so
rate-limited code can be tested without real waiting.

## Sharing one bucket between tasks

`acquire` takes `&mut self`. One bucket therefore serves one caller at a time,
and the compiler enforces it. This is deliberate: the bucket needs no lock and
no queue of its own, and a single task pays nothing for sharing it does not
use.

When several tasks must respect the same limit, wrap the bucket in a Tokio
mutex. Tasks then queue on the mutex and receive permits in the order they
asked:

```rust,no_run
use std::num::NonZeroU32;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_token_bucket::TokenBucket;

#[tokio::main]
async fn main() {
    // Four workers that together start at most 10 jobs per second.
    let rate = NonZeroU32::new(10).expect("the rate is not zero");
    let bucket = Arc::new(Mutex::new(TokenBucket::new(rate)));

    let mut workers = Vec::new();
    for worker in 0..4 {
        let bucket = Arc::clone(&bucket);
        workers.push(tokio::spawn(async move {
            for job in 0..25 {
                bucket.lock().await.acquire().await;
                println!("worker {worker} starts job {job}");
            }
        }));
    }

    for worker in workers {
        worker.await.expect("the worker did not panic");
    }
}
```

The lock is released as soon as the permit is taken, so it is never held while
a job runs.

## Rate limiting is not concurrency limiting

These are two different limits, and it is easy to confuse them:

- A **rate limit** caps how many operations *start* per second. This crate.
- A **concurrency limit** caps how many operations *run at the same time*.
  That is a semaphore, such as `tokio::sync::Semaphore`.

A token bucket does not know when an operation finishes. With a rate of 10 per
second and operations that each take 5 seconds, about 50 of them run at the
same time. If that is too many, use both limits together: take a semaphore
slot first, then a rate permit, then start the operation.

```rust,no_run
use std::num::NonZeroU32;
use std::sync::Arc;

use tokio::sync::Semaphore;
use tokio_token_bucket::TokenBucket;

#[tokio::main]
async fn main() {
    // Start at most 10 downloads per second, with at most 4 running at once.
    let rate = NonZeroU32::new(10).expect("the rate is not zero");
    let mut bucket = TokenBucket::new(rate);
    let running = Arc::new(Semaphore::new(4));

    for file in 0..100 {
        let slot = Arc::clone(&running)
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");
        bucket.acquire().await;

        tokio::spawn(async move {
            download(file).await;
            drop(slot); // frees the slot for the next download
        });
    }
}

async fn download(file: u32) {
    println!("downloading file {file}");
}
```

## What it leaves out

The crate is one type with three methods (`new`, `with_burst`, `acquire`).
The following are not part of it:

- **No rejecting.** There is no `try_acquire`; a caller over the limit waits.
  To give up instead, put a timeout around `acquire` as shown above.
- **One permit per call.** An operation that should count as several permits
  calls `acquire` several times.
- **Whole permits per second.** The slowest rate is 1 per second. Slower paces
  (one per minute, for example) need a plain `tokio::time::interval`.
- **One process.** The bucket lives in memory. It does not coordinate a limit
  across processes or machines.
- **No per-key limits.** One bucket is one limit. For a limit per user or per
  host, keep one bucket per key in your own map.

## What it costs

A `TokenBucket` is four small fields: the capacity, the refill interval, the
permits left, and the time of the last refill. It:

- allocates nothing, neither when created nor when acquiring;
- spawns no background task and runs no timer while nobody is waiting;
- keeps no queue and never holds on to your work items;
- contains no `unsafe` code and depends only on Tokio's `time` feature.

## Requirements

- A Tokio runtime with the time driver enabled (`enable_time()` or
  `enable_all()` on the runtime builder; `#[tokio::main]` enables it).
- Rust 1.89.0 or later.

## License

Licensed under either of:

- Apache License, Version 2.0
- MIT License

at your option.
