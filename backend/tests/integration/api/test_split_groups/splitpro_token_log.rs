//! Connecting SplitPro keeps the session token out of the log (#400).
//!
//! SplitPro's database is a schema of its own in the test database, and its API a server on
//! localhost.

use super::splitpro_replies::{CapturedLog, splitpro_answering};
use super::*;
use diesel::sql_types::Text;
use master_of_coin_backend::handlers::splitpro_integration::connect_instance;
use master_of_coin_backend::services::exchange_rate_service::MockExchangeRateProvider;
use master_of_coin_backend::{AppState, Config};
use tracing::Level;

/// SplitPro's tables in a schema that is dropped with this value.
struct SplitProDatabase {
    pool: DbPool,
    schema: String,
}

impl SplitProDatabase {
    fn new(pool: &DbPool) -> Self {
        let database = Self {
            pool: pool.clone(),
            schema: format!("splitpro_{}", Uuid::new_v4().simple()),
        };
        let schema = &database.schema;
        database.run(&format!(
            r#"CREATE SCHEMA {schema};
            CREATE TABLE {schema}."User" (id int PRIMARY KEY, email text);
            CREATE TABLE {schema}."Session" (
                id text PRIMARY KEY, "sessionToken" text, "userId" int, expires timestamp
            );
            INSERT INTO {schema}."User" VALUES (900001, 'me@example.test');"#
        ));
        database
    }

    fn run(&self, sql: &str) {
        let mut conn = self.pool.get().unwrap();
        diesel::connection::SimpleConnection::batch_execute(&mut conn, sql).unwrap();
    }

    /// The test database's address, looking at this schema only.
    fn url(&self) -> String {
        let url = get_test_database_url();
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}options=-csearch_path%3D{}", self.schema)
    }

    /// The token of the one session there is.
    fn session_token(&self) -> String {
        #[derive(QueryableByName)]
        struct Session {
            #[diesel(sql_type = Text)]
            token: String,
        }
        let mut conn = self.pool.get().unwrap();
        diesel::sql_query(format!(
            r#"SELECT "sessionToken" AS token FROM {}."Session""#,
            self.schema
        ))
        .get_result::<Session>(&mut conn)
        .unwrap()
        .token
    }
}

impl Drop for SplitProDatabase {
    fn drop(&mut self) {
        self.run(&format!("DROP SCHEMA {} CASCADE", self.schema));
    }
}

/// No eight characters in a row of the token are in the log.
fn assert_no_part_of(token: &str, log: &str) {
    for start in 0..=token.len() - 8 {
        let part = &token[start..start + 8];
        assert!(!log.contains(part), "{part} of {token} is in:\n{log}");
    }
}

/// Every level counts: at debug, the database client logs each statement's parameters.
#[tokio::test]
async fn test_connecting_splitpro_keeps_the_session_token_out_of_the_log() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let splitpro = SplitProDatabase::new(&fx.pool);
    let reply = json!({ "result": { "data": { "json": { "id": 900001 } } } });
    let base_url = splitpro_answering("200 OK", reply.to_string()).await;
    let state = AppState::with_exchange_provider(
        fx.pool.clone(),
        Config::from_env().unwrap(),
        Arc::new(MockExchangeRateProvider::new()),
    );

    // The first time adds a session, the second renews it with a new token.
    let mut tokens = Vec::new();
    for session in ["Created new SplitPro", "Updated existing SplitPro"] {
        let (log, _guard) = CapturedLog::start(Level::TRACE);

        connect_instance(
            &state,
            fx.user_id,
            "me@example.test",
            base_url.clone(),
            &splitpro.url(),
        )
        .await
        .expect("SplitPro accepts the session");

        let (log, token) = (log.text(), splitpro.session_token());
        for line in [
            session,
            "with parameters: [",
            "Created SplitPro session for user",
            "Validating SplitPro credentials: base_url=",
            "SplitPro query request: ",
        ] {
            assert!(log.contains(line), "{line} is missing from:\n{log}");
        }
        assert_no_part_of(&token, &log);
        tokens.push(token);
    }
    assert_ne!(tokens[0], tokens[1]);
}
