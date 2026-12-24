//! A process-wide cap on concurrent Argon2 work (#127).
//!
//! `Argon2::default()` uses m_cost = 19456 KiB, so every hash or verify allocates a
//! ~19 MiB block. Nothing bounded how many ran at once: a burst of 19 API-key requests
//! allocated ~360 MiB inside a 128 MiB container and the kernel OOM-killed the server
//! (the 502s in #127). Every Argon2 call in the crate goes through [`run`], which lets
//! at most [`MAX_CONCURRENT`] run together, so the peak Argon2 cost is bounded at
//! `MAX_CONCURRENT x 19 MiB` however many logins or first-use API keys arrive at once.
//!
//! The gate blocks the calling thread while it waits. That is the same cost the call
//! already had (Argon2 itself blocks for its whole run); the alternative was an
//! unbounded allocation.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// How many Argon2 computations may run at the same time.
pub const MAX_CONCURRENT: usize = 2;

static IN_FLIGHT: Mutex<usize> = Mutex::new(0);
static RELEASED: Condvar = Condvar::new();
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// Run `f` (an Argon2 hash or verify) once a slot is free.
pub fn run<R>(f: impl FnOnce() -> R) -> R {
    {
        let mut in_flight = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        while *in_flight >= MAX_CONCURRENT {
            in_flight = RELEASED.wait(in_flight).unwrap_or_else(|e| e.into_inner());
        }
        *in_flight += 1;
        PEAK.fetch_max(*in_flight, Ordering::SeqCst);
    }

    // Release the slot even if `f` panics.
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            let mut in_flight = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
            *in_flight -= 1;
            RELEASED.notify_one();
        }
    }
    let _slot = Slot;
    f()
}

/// The most Argon2 computations this process has ever had running at once.
/// Never exceeds [`MAX_CONCURRENT`]; the #127 regression tests assert that.
pub fn peak_in_flight() -> usize {
    PEAK.load(Ordering::SeqCst)
}
