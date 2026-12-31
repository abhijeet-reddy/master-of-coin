//! Zerodha: shares held on Kite and mutual funds held on Coin (#425).
//!
//! A Zerodha session ends at 6 AM in India every day and can't be renewed without the user.
//! So a sign-in reads the exact units, and between sign-ins the daily price refresh (#418)
//! values them. [`kite`] talks to Zerodha, [`service`] decides what is stored.

pub mod kite;
pub mod service;

pub use kite::{AppKey, HeldUnits, Kite, KiteError, KiteSession};
pub use service::{CallbackOutcome, ReadOutcome, ZerodhaService};
