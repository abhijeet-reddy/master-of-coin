//! Requests to external providers reuse the app's HTTP clients (#176).
//!
//! Every client the server uses is routed to a proxy on localhost that records which
//! hosts were asked for, so no test reaches a real provider, and a handler that built
//! its own client would never show up at the proxy.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::common::*;
use axum_test::TestServer;
use chrono::{Duration, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    models::NewSplitProvider,
    repositories,
    schema::split_providers,
    services::{
        bank_provider::{BankProviders, TrueLayerEnvironment, TrueLayerProvider},
        bank_sync_service,
        exchange_rate_service::LiveExchangeRateProvider,
        http_clients::{ProviderClients, build_client, clients_built_on_this_thread},
        investment_provider::all_investment_providers,
        split_provider::all_providers,
        split_sync_service::SplitSyncService,
    },
    types::{BankProviderType, SplitProviderType},
    utils::encryption,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

/// How often each endpoint is called.
const REQUESTS: usize = 3;

/// A local HTTP proxy. HTTPS tunnels are refused with a 502; plain HTTP requests get an
/// empty SuperJSON list on a connection that stays open.
struct FakeProxy {
    url: String,
    /// Requests per target host.
    requests: Arc<Mutex<HashMap<String, usize>>>,
    /// Connections that carried plain HTTP requests, per target host.
    connections: Arc<Mutex<HashMap<String, usize>>>,
}

impl FakeProxy {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            requests: Arc::default(),
            connections: Arc::default(),
        };
        let (requests, connections) = (proxy.requests.clone(), proxy.connections.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, requests.clone(), connections.clone()));
            }
        });
        proxy
    }

    fn client(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(&self.url).unwrap())
            .build()
            .unwrap()
    }

    fn requests_to(&self, host: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .get(host)
            .copied()
            .unwrap_or(0)
    }

    fn connections_to(&self, host: &str) -> usize {
        self.connections
            .lock()
            .unwrap()
            .get(host)
            .copied()
            .unwrap_or(0)
    }
}

async fn serve(
    mut stream: TcpStream,
    requests: Arc<Mutex<HashMap<String, usize>>>,
    connections: Arc<Mutex<HashMap<String, usize>>>,
) {
    let mut buffer = Vec::new();
    let mut first = true;
    loop {
        // None of the requests under test has a body, so the head is the whole request.
        while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            }
        }
        let head = String::from_utf8_lossy(&buffer).to_string();
        buffer.clear();

        let mut words = head.split_whitespace();
        let method = words.next().unwrap();
        let target = words.next().unwrap();
        let host = target
            .trim_start_matches("http://")
            .split(['/', ':'])
            .next()
            .unwrap()
            .to_string();
        *requests.lock().unwrap().entry(host.clone()).or_default() += 1;

        if method == "CONNECT" {
            let refused = "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n";
            let _ = stream.write_all(refused.as_bytes()).await;
            return;
        }
        if first {
            *connections.lock().unwrap().entry(host).or_default() += 1;
            first = false;
        }
        let body = r#"{"result":{"data":{"json":[]}}}"#;
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        if stream.write_all(answer.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// A server whose provider clients all go through `proxy`.
async fn proxied_server(proxy: &FakeProxy) -> TestServer {
    let clients = ProviderClients {
        splitwise: proxy.client(),
        splitpro: proxy.client(),
        truelayer: proxy.client(),
        trading212: proxy.client(),
        zerodha: proxy.client(),
        prices: proxy.client(),
    };
    let truelayer = TrueLayerProvider::new(
        clients.truelayer.clone(),
        "client-id".to_string(),
        "client-secret".to_string(),
        TrueLayerEnvironment::Sandbox,
    );
    let rates = LiveExchangeRateProvider::with_api_key(proxy.client(), "key".to_string());
    create_test_server_with_state(|state| {
        state.exchange_rate_provider = Arc::new(rates);
        state.split_sync = Some(SplitSyncService::with_providers(
            state.db.clone(),
            all_providers(&clients),
        ));
        state.bank_providers = Arc::new(BankProviders::from([(
            BankProviderType::TrueLayer,
            Arc::new(truelayer) as _,
        )]));
        state.investment_providers = Arc::new(all_investment_providers(&clients));
        state.provider_clients = clients;
    })
    .await
}

fn connect_split_provider(user_id: Uuid, provider_type: SplitProviderType, creds: Value) -> Uuid {
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::insert_into(split_providers::table)
        .values(&NewSplitProvider {
            user_id,
            provider_type,
            credentials: json!({ "encrypted": encryption::encrypt_credentials(&creds).unwrap() }),
            is_active: true,
        })
        .returning(split_providers::id)
        .get_result(&mut conn)
        .unwrap()
}

#[tokio::test]
async fn test_provider_requests_build_no_http_clients() {
    let proxy = FakeProxy::start().await;
    let server = proxied_server(&proxy).await;
    let auth = register_unique_test_user(&server, "clients176").await;
    let pool = get_test_db_pool();
    let _cleanup = UserCleanup {
        pool: pool.clone(),
        user_id: auth.user.id,
    };

    let splitwise = connect_split_provider(
        auth.user.id,
        SplitProviderType::Splitwise,
        json!({ "access_token": "token", "refresh_token": "", "splitwise_user_id": 1 }),
    );
    let splitpro = connect_split_provider(
        auth.user.id,
        SplitProviderType::SplitPro,
        json!({ "base_url": "http://splitpro.test", "session_token": "token", "splitpro_user_id": 1 }),
    );

    let account = create_test_account(&server, &auth.token, "Current").await;
    let creds = json!({
        "access_token": "token",
        "refresh_token": "refresh",
        "token_expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
    });
    let creds = Value::String(encryption::encrypt_credentials(&creds).unwrap());
    let bank = bank_sync_service::store_connection(&pool, auth.user.id, account.id, creds)
        .await
        .unwrap();
    repositories::bank_provider::update_external_account_id(&pool, bank.id, "ext-1")
        .await
        .unwrap();

    let response = post_authenticated(
        &server,
        "/api/v1/accounts",
        &auth.token,
        &json!({ "name": "Broker", "account_type": "INVESTMENT", "currency": "EUR" }),
    )
    .await;
    assert_status(&response, 201);
    let broker: Value = extract_json(response);
    let connect_broker = json!({
        "account_id": broker["id"],
        "provider_type": "TRADING_212",
        "api_key": "key",
        "api_secret": "secret",
        "environment": "demo",
    });

    let built_before = clients_built_on_this_thread();
    // Each endpoint, the host its requests must reach, and its status given the proxy's answer.
    let endpoints = [
        (
            format!("/api/v1/integrations/providers/{splitwise}/groups"),
            "secure.splitwise.com",
            502,
        ),
        (
            format!("/api/v1/integrations/providers/{splitwise}/friends"),
            "secure.splitwise.com",
            502,
        ),
        (
            "/api/v1/integrations/splitwise/friends".to_string(),
            "secure.splitwise.com",
            502,
        ),
        (
            format!("/api/v1/integrations/providers/{splitpro}/friends"),
            "splitpro.test",
            200,
        ),
        (
            "/api/v1/integrations/splitpro/friends".to_string(),
            "splitpro.test",
            200,
        ),
        (
            format!("/api/v1/bank-providers/{}/balance", bank.id),
            "api.truelayer-sandbox.com",
            500,
        ),
        (
            format!("/api/v1/bank-providers/{}/accounts", bank.id),
            "api.truelayer-sandbox.com",
            500,
        ),
        // A failed fetch is not cached, so every one of these asks the rates API (#210).
        (
            "/api/v1/exchange-rates".to_string(),
            "v6.exchangerate-api.com",
            500,
        ),
    ];
    for (path, host, status) in &endpoints {
        let seen = proxy.requests_to(host);
        for _ in 0..REQUESTS {
            assert_status(
                &get_authenticated(&server, path, &auth.token).await,
                *status,
            );
        }
        // The balance comes with the pending payments, a request of their own (#368).
        let each = if path.ends_with("/balance") { 2 } else { 1 };
        assert_eq!(
            clients_built_on_this_thread(),
            built_before,
            "{path} must not build an HTTP client"
        );
        assert_eq!(
            proxy.requests_to(host) - seen,
            each * REQUESTS,
            "{path} must send every request through the app's client"
        );
    }

    let path = "/api/v1/investment-providers";
    for _ in 0..REQUESTS {
        let response = post_authenticated(&server, path, &auth.token, &connect_broker).await;
        assert_status(&response, 422);
    }
    assert_eq!(proxy.requests_to("demo.trading212.com"), REQUESTS);
    assert_eq!(
        clients_built_on_this_thread(),
        built_before,
        "{path} must not build an HTTP client"
    );

    // What sharing the client buys: both SplitPro endpoints used one connection throughout.
    assert_eq!(proxy.requests_to("splitpro.test"), 2 * REQUESTS);
    assert_eq!(proxy.connections_to("splitpro.test"), 1);
}

#[test]
fn test_client_counter_counts_every_build() {
    let before = clients_built_on_this_thread();
    build_client();
    assert_eq!(clients_built_on_this_thread() - before, 1);
    ProviderClients::build();
    assert_eq!(clients_built_on_this_thread() - before, 7);
}

/// The counter only sees clients built by `build_client`, so nothing else may build one.
#[test]
fn test_http_clients_are_only_built_in_one_place() {
    fn scan(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                let builds = [
                    "Client::new()",
                    "Client::builder()",
                    "Client::default()",
                    // Builds a client for the one call.
                    "reqwest::get(",
                ]
                .iter()
                .any(|pattern| source.contains(pattern));
                if builds {
                    found.push(path.file_name().unwrap().to_string_lossy().to_string());
                }
            }
        }
    }
    let mut found = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert_eq!(found, ["http_clients.rs"]);
}
