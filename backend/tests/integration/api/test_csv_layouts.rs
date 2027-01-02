//! Remembering which column is which in a bank's CSV (#445).

use axum_test::{TestResponse, TestServer};
use http::{Method, header::AUTHORIZATION};
use serde_json::{Value, json};

use super::common::{
    auth_helpers::register_unique_test_user, test_server::create_test_server_with_state,
};

const PATH: &str = "/api/v1/transactions/import/layouts";

struct Scene {
    server: TestServer,
    token: String,
}

impl Scene {
    async fn new() -> Self {
        let server = create_test_server_with_state(|_| {}).await;
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let auth = register_unique_test_user(&server, &format!("csv_{}", &unique[..12])).await;
        let token = format!("Bearer {}", auth.token);
        Self { server, token }
    }

    async fn send(&self, method: Method, body: Option<&Value>) -> TestResponse {
        let request = self.server.method(method, PATH).add_header(
            AUTHORIZATION,
            self.token.parse::<http::HeaderValue>().unwrap(),
        );
        match body {
            Some(body) => request.json(body).await,
            None => request.await,
        }
    }

    async fn list(&self) -> Value {
        let answer = self.send(Method::GET, None).await;
        assert_eq!(answer.status_code(), 200, "{}", answer.text());
        answer.json()
    }

    async fn save(&self, layout: &Value) {
        let answer = self.send(Method::PUT, Some(layout)).await;
        assert_eq!(answer.status_code(), 204, "{}", answer.text());
    }
}

fn savings() -> Value {
    json!({
        "header": ["txn date", "narration", "withdrawal", "deposit", "balance"],
        "columns": {
            "date": 0, "date_order": "dmy", "description": 1,
            "amounts": { "kind": "two", "money_out": 2, "money_in": 3 },
        },
    })
}

fn card() -> Value {
    json!({
        "header": ["date", "merchant", "amount", "dr / cr"],
        "columns": {
            "date": 0, "date_order": null, "description": 1,
            "amounts": { "kind": "one", "column": 2, "plain": "out", "direction_column": 3 },
        },
    })
}

#[tokio::test]
async fn test_a_layout_is_kept_per_set_of_columns_and_can_be_changed() {
    let s = Scene::new().await;
    assert_eq!(s.list().await, json!([]));
    s.save(&savings()).await;
    s.save(&card()).await;
    assert_eq!(s.list().await, json!([card(), savings()]));

    let mut changed = savings();
    changed["columns"]["date_order"] = json!("mdy");
    s.save(&changed).await;
    assert_eq!(s.list().await, json!([changed, card()]));
}

#[tokio::test]
async fn test_a_layout_is_only_its_owners() {
    let (owner, stranger) = (Scene::new().await, Scene::new().await);
    owner.save(&savings()).await;
    assert_eq!(stranger.list().await, json!([]));

    let mut other = savings();
    other["columns"]["date_order"] = json!("mdy");
    stranger.save(&other).await;
    assert_eq!(owner.list().await, json!([savings()]));
}

#[tokio::test]
async fn test_a_layout_with_long_column_names_is_kept() {
    let s = Scene::new().await;
    let mut wide = savings();
    // Far more than an index entry can hold.
    wide["header"] = (0..100)
        .map(|i| format!("{i} {}", "é".repeat(190)))
        .collect();
    s.save(&wide).await;
    s.save(&wide).await;
    assert_eq!(s.list().await, json!([wide]));
}

#[tokio::test]
async fn test_a_layout_that_makes_no_sense_is_refused() {
    let s = Scene::new().await;
    let with = |pointer: &str, value: Value| {
        let mut layout = savings();
        *layout.pointer_mut(pointer).unwrap() = value;
        layout
    };
    for (layout, why) in [
        (with("/header", json!(["date"])), "between 2 and 100"),
        (with("/header/0", json!("x".repeat(201))), "too long"),
        (with("/header/0", json!("two\nlines")), "line break"),
        (with("/columns/description", json!(5)), "not in the file"),
        (with("/columns/amounts/money_in", json!(2)), "same column"),
    ] {
        let refused = s.send(Method::PUT, Some(&layout)).await;
        assert_eq!(refused.status_code(), 422, "{layout}");
        assert!(refused.text().contains(why), "{}", refused.text());
    }
    assert_eq!(s.list().await, json!([]));
}
