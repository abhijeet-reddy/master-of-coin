//! SplitPro replies holding accents and emoji (#312).
//!
//! The real provider talks to a server on localhost. The replies are cut short only in the
//! log, and log arguments are read only while something listens, so every test installs a
//! subscriber.

use super::*;
use master_of_coin_backend::services::split_provider::{SplitProProvider, SplitProviderError};
use std::sync::{LazyLock, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tracing::subscriber::NoSubscriber;
use tracing::{Dispatch, Level};
use tracing_subscriber::util::SubscriberInitExt;

/// Log output kept in memory.
#[derive(Clone, Default)]
pub(crate) struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl CapturedLog {
    /// Capture this thread's log, which is where a `#[tokio::test]` runs its future.
    ///
    /// While only one subscriber exists, `tracing` lets the first thread that reaches a log
    /// line decide for all of them whether it is logged. A test without a subscriber then
    /// switches it off here too. A second subscriber that is never dropped prevents that.
    ///
    /// Libraries that log through the `log` crate are captured as well, as in the server.
    pub(crate) fn start(level: Level) -> (Self, tracing::subscriber::DefaultGuard) {
        static SECOND: LazyLock<Dispatch> = LazyLock::new(|| Dispatch::new(NoSubscriber::new()));
        LazyLock::force(&SECOND);
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(level)
            .with_writer(move || writer.clone())
            .finish();
        (log, subscriber.set_default())
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// A SplitPro that gives every request the same answer. Returns its base URL.
pub(super) async fn splitpro_answering(status: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            // Only queries (GET) are answered, so the head is the whole request.
            let mut request = Vec::new();
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let mut chunk = [0u8; 4096];
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&chunk[..n]),
                }
            }
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    base_url
}

fn credentials(base_url: &str) -> serde_json::Value {
    json!({
        "base_url": base_url,
        "session_token": "stub-token",
        "splitpro_user_id": 900001,
    })
}

/// An error reply where both byte 200 and byte 500 fall inside a character.
fn accented_error() -> String {
    let body = format!("x{}", "é😀".repeat(200));
    assert!(!body.is_char_boundary(200) && !body.is_char_boundary(500));
    body
}

fn first_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

#[tokio::test]
async fn test_a_failed_splitpro_reply_is_cut_at_a_character_in_the_log() {
    let body = accented_error();
    let base_url = splitpro_answering("500 Internal Server Error", body.clone()).await;
    let (log, _guard) = CapturedLog::start(Level::WARN);

    let error = SplitProProvider::new(reqwest::Client::new())
        .get_expenses(&credentials(&base_url), Some("2"), None, None, None, None)
        .await
        .expect_err("SplitPro answered 500");

    // The caller gets the whole reply; only the log is cut.
    assert!(
        matches!(&error, SplitProviderError::ApiError(message) if message.ends_with(&body)),
        "{error}"
    );
    let log = log.text();
    assert!(
        log.contains(&format!("- {}\n", first_chars(&body, 200))),
        "{log}"
    );
}

/// With debug logging on, every reply is logged, good ones included.
#[tokio::test]
async fn test_a_good_splitpro_reply_is_cut_at_a_character_in_the_debug_log() {
    let user = json!({ "id": 900001, "name": "é😀".repeat(200) });
    let mut body = json!({ "result": { "data": { "json": user } } }).to_string();
    // Leading spaces are valid JSON, and move byte 500 inside a character.
    while body.is_char_boundary(500) {
        body.insert(0, ' ');
    }
    let base_url = splitpro_answering("200 OK", body.clone()).await;
    let (log, _guard) = CapturedLog::start(Level::DEBUG);

    let valid = SplitProProvider::new(reqwest::Client::new())
        .validate_credentials(&credentials(&base_url))
        .await
        .expect("SplitPro answered 200");

    assert!(valid);
    let log = log.text();
    assert!(
        log.contains(&format!("body={}\n", first_chars(&body, 500))),
        "{log}"
    );
}

/// What the panic cost: the sync stopped without a trace. It must leave a failed record.
#[tokio::test]
async fn test_a_sync_records_a_failed_splitpro_reply_with_accents() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (_, _, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let body = accented_error();
    let base_url = splitpro_answering("500 Internal Server Error", body.clone()).await;
    {
        // Point the fixture's SplitPro connection at the local server.
        let encrypted = encryption::encrypt_credentials(&credentials(&base_url)).unwrap();
        let mut conn = fx.pool.get().unwrap();
        diesel::update(split_providers::table.find(splitpro_id))
            .set(split_providers::credentials.eq(json!({ "encrypted": encrypted })))
            .execute(&mut conn)
            .unwrap();
        diesel::update(
            person_split_configs::table.filter(person_split_configs::person_id.eq(nikil)),
        )
        .set(person_split_configs::external_user_id.eq("900002"))
        .execute(&mut conn)
        .unwrap();
    }
    let splitpro: Arc<dyn SplitProviderImpl> =
        Arc::new(SplitProProvider::new(reqwest::Client::new()));
    let service = SplitSyncService::with_providers(
        fx.pool.clone(),
        HashMap::from([(SplitProviderType::SplitPro, splitpro)]),
    );
    let transaction = fx.add_transaction_with_group(
        "Café dinner",
        "-31.20",
        "2026-12-01T12:00:00Z",
        None,
        &[nikil],
    );
    let (_log, _guard) = CapturedLog::start(Level::WARN);

    // Whether the caller sees an error is the sync's own rule; the record is what counts.
    let result = service.sync_transaction(transaction).await;

    let record = record_for(&fx, transaction, nikil, splitpro_id)
        .unwrap_or_else(|| panic!("the failure must be recorded, got {result:?}"));
    assert_eq!(record.sync_status, "failed");
    let reason = record.last_error.unwrap_or_default();
    assert!(reason.contains(&body), "{reason}");
}
