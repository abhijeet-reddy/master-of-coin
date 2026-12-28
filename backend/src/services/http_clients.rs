//! The HTTP clients used to reach external providers.
//!
//! A `reqwest::Client` owns a TLS context and a connection pool, so building one per
//! request pays the setup every time and never reuses a connection (#176). Clients are
//! built once, kept in `AppState`, and cloned from there; a clone shares the same pool.
//!
//! [`build_client`] is the only place that constructs a client. It counts what it
//! builds, so a test can assert that serving requests builds none.

use std::cell::Cell;

use reqwest::Client;

thread_local! {
    static CLIENTS_BUILT: Cell<usize> = const { Cell::new(0) };
}

/// Build a new HTTP client. Call this at startup, never while serving a request.
pub fn build_client() -> Client {
    CLIENTS_BUILT.with(|built| built.set(built.get() + 1));
    Client::new()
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
}

impl ProviderClients {
    /// Build a client for every provider.
    pub fn build() -> Self {
        Self {
            splitwise: build_client(),
            splitpro: build_client(),
            truelayer: build_client(),
            trading212: build_client(),
        }
    }
}
