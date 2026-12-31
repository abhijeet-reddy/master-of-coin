//! The HTTP clients used to reach external providers.
//!
//! A `reqwest::Client` owns a TLS context and a connection pool, so building one per
//! request pays the setup every time and never reuses a connection (#176). Clients are
//! built once, kept in `AppState`, and cloned from there; a clone shares the same pool.
//!
//! [`build_client`] is the only place that constructs a client. It counts what it
//! builds, so a test can assert that serving requests builds none.

use std::cell::Cell;
use std::time::Duration;

use reqwest::{Client, ClientBuilder};

/// How long one split provider call may take before it counts as failed.
///
/// A split sync holds its transaction's lock while it calls the provider (#198), so a
/// call that never answered would block every later sync of that transaction.
const SPLIT_PROVIDER_TIMEOUT: Duration = Duration::from_secs(30);

/// How long one price lookup may take. The web app gives a request 10 seconds, and a form
/// waits for the first price.
const PRICE_TIMEOUT: Duration = Duration::from_secs(8);

/// How long one Zerodha call may take. The user waits for it, right after signing in.
const ZERODHA_TIMEOUT: Duration = Duration::from_secs(8);

thread_local! {
    static CLIENTS_BUILT: Cell<usize> = const { Cell::new(0) };
}

/// Build a new HTTP client. Call this at startup, never while serving a request.
pub fn build_client() -> Client {
    build(Client::builder())
}

fn build_split_client() -> Client {
    build(Client::builder().timeout(SPLIT_PROVIDER_TIMEOUT))
}

fn build(builder: ClientBuilder) -> Client {
    CLIENTS_BUILT.with(|built| built.set(built.get() + 1));
    // The same failure `Client::new()` panics on: no TLS backend at startup.
    builder.build().expect("Failed to build an HTTP client")
}

/// How many clients [`build_client`] has built on the current thread.
///
/// Per thread rather than per process so that a test, whose requests all run on its own
/// single-threaded runtime, is not disturbed by servers other tests start in parallel.
pub fn clients_built_on_this_thread() -> usize {
    CLIENTS_BUILT.with(Cell::get)
}

/// One HTTP client per external provider. Cloning is cheap and shares the pools.
#[derive(Clone)]
pub struct ProviderClients {
    pub splitwise: Client,
    pub splitpro: Client,
    pub truelayer: Client,
    pub trading212: Client,
    pub zerodha: Client,
    /// Market prices, whichever source they come from
    pub prices: Client,
}

impl ProviderClients {
    /// Build a client for every provider.
    pub fn build() -> Self {
        Self {
            splitwise: build_split_client(),
            splitpro: build_split_client(),
            truelayer: build_client(),
            trading212: build_client(),
            zerodha: build(Client::builder().timeout(ZERODHA_TIMEOUT)),
            prices: build(Client::builder().timeout(PRICE_TIMEOUT)),
        }
    }
}
