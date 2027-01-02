//! The two requests behind a PDF import: read the file, then check its rows.

use axum_test::multipart::{MultipartForm, Part};
use axum_test::{TestResponse, TestServer};
use http::header::AUTHORIZATION;
use serde_json::{Value, json};
use std::path::PathBuf;

use super::common::{
    auth_helpers::register_unique_test_user, test_server::create_test_server_with_state,
};
use super::{READER, pdf, samples};
use master_of_coin_backend::services::statement::StatementBank;

struct Scene {
    server: TestServer,
    token: String,
}

impl Scene {
    async fn new(name: &str) -> Self {
        Self::with_reader(name, READER.into()).await
    }

    async fn with_reader(name: &str, reader: PathBuf) -> Self {
        let server = create_test_server_with_state(|s| s.statement_reader = reader).await;
        let unique = uuid::Uuid::new_v4().simple().to_string();
        let auth = register_unique_test_user(&server, &format!("{name}_{}", &unique[..12])).await;
        let token = format!("Bearer {}", auth.token);
        Self { server, token }
    }

    async fn account(&self, currency: &str) -> String {
        let body = json!({ "name": "Card", "account_type": "CREDIT_CARD", "currency": currency });
        let made = self.post("/api/v1/accounts", &body).await;
        assert_eq!(made.status_code(), 201, "{}", made.text());
        made.json::<Value>()["id"].as_str().unwrap().to_string()
    }

    async fn post(&self, path: &str, body: &Value) -> TestResponse {
        let request = self.server.post(path).json(body);
        request
            .add_header(
                AUTHORIZATION,
                self.token.parse::<http::HeaderValue>().unwrap(),
            )
            .await
    }

    async fn upload(&self, file: Vec<u8>, fields: &[(&str, &str)]) -> TestResponse {
        let mut form = MultipartForm::new().add_part("file", Part::bytes(file).file_name("s.pdf"));
        for (name, value) in fields {
            form = form.add_part(*name, Part::text(value.to_string()));
        }
        self.server
            .post("/api/v1/transactions/import/statement")
            .add_header(
                AUTHORIZATION,
                self.token.parse::<http::HeaderValue>().unwrap(),
            )
            .multipart(form)
            .await
    }

    /// The answer to an upload that was read or refused in a normal way.
    async fn read(&self, file: Vec<u8>, fields: &[(&str, &str)]) -> Value {
        let answer = self.upload(file, fields).await;
        assert_eq!(answer.status_code(), 200, "{}", answer.text());
        answer.json()
    }
}

#[tokio::test]
async fn test_a_pdf_goes_from_upload_to_checked_rows() {
    let s = Scene::new("pdf").await;
    let account = s.account("INR").await;
    let answer = s
        .read(pdf::bytes(samples::of(StatementBank::SbiCard)), &[])
        .await;
    let statement = &answer["statement"];
    assert_eq!(statement["bank"], "sbi_card");
    assert_eq!(statement["currency"], "INR");
    assert_eq!(statement["from"], "2026-11-11");
    assert_eq!(statement["totals"]["closing"], "6997.50");
    assert_eq!(statement["rows"].as_array().unwrap().len(), 5);

    // One of the rows is in the account already.
    let row = &statement["rows"][1];
    let existing = json!({
        "account_id": account, "title": "Paper Lane", "amount": -1499.0,
        "date": format!("{}T09:00:00Z", row["date"].as_str().unwrap()),
    });
    let made = s.post("/api/v1/transactions", &existing).await;
    assert_eq!(made.status_code(), 201, "{}", made.text());

    let ask = json!({ "account_id": account, "currency": "INR", "rows": statement["rows"] });
    let checked = s.post("/api/v1/transactions/import/check", &ask).await;
    assert_eq!(checked.status_code(), 200, "{}", checked.text());
    let checked: Value = checked.json();
    let rows = checked["data"]["transactions"].as_array().unwrap();
    assert_eq!(rows[0]["title"], "PAYMENT RECEIVED");
    assert_eq!(rows[0]["amount"], "5000.00");
    assert_eq!(rows[0]["date"], "2026-11-18T12:00:00Z");
    let duplicates: Vec<bool> = rows
        .iter()
        .map(|r| r["is_potential_duplicate"].as_bool().unwrap())
        .collect();
    assert_eq!(duplicates, [false, true, false, false, false]);
    assert_eq!(checked["data"]["summary"]["total"], 5);
}

#[tokio::test]
async fn test_a_file_with_several_accounts_gives_each_of_them() {
    let s = Scene::new("accs").await;
    let file = pdf::bytes(samples::of(StatementBank::IciciAccount));
    let answer = s.read(file, &[]).await;
    assert_eq!(answer.get("statement"), None);
    let accounts = answer["accounts"].as_array().unwrap();
    let numbers: Vec<_> = accounts.iter().map(|a| a["account"].clone()).collect();
    assert_eq!(numbers, ["1234", "5678"]);
    assert_eq!(accounts[0]["rows"][0]["balance"], "1850.00");

    // The rows go to the check as they came.
    let account = s.account("INR").await;
    let ask = json!({ "account_id": account, "currency": "INR", "rows": accounts[1]["rows"] });
    let checked = s.post("/api/v1/transactions/import/check", &ask).await;
    assert_eq!(checked.status_code(), 200, "{}", checked.text());
    let rows = checked.json::<Value>()["data"]["transactions"].clone();
    assert_eq!(rows[0]["title"], "INTEREST");
    assert_eq!(rows[0]["amount"], "4.00");
}

#[tokio::test]
async fn test_a_locked_pdf_asks_for_its_password() {
    let s = Scene::new("lock").await;
    let file = || {
        pdf::locked(
            samples::of(StatementBank::YesBank),
            "TEST0101",
            pdf::Lock::Aes128,
        )
    };
    assert_eq!(s.read(file(), &[]).await["problem"]["code"], "locked");
    let empty = s.read(file(), &[("password", "")]).await;
    assert_eq!(empty["problem"]["code"], "locked");
    let wrong = s.read(file(), &[("password", "nope")]).await;
    assert_eq!(wrong["problem"]["code"], "wrong_password");
    assert!(!wrong.to_string().contains("nope"));
    let open = s.read(file(), &[("password", "TEST0101")]).await;
    assert_eq!(open["statement"]["bank"], "yes_bank");
}

#[tokio::test]
async fn test_a_chosen_bank_and_other_problems_are_answered_in_words() {
    let s = Scene::new("bank").await;
    let file = pdf::bytes(samples::of(StatementBank::Hdfc));
    let other = s.read(file.clone(), &[("bank", "icici")]).await;
    assert_eq!(
        other["problem"],
        json!({
            "code": "not_this_bank", "bank": "icici",
            "message": "This doesn't look like a statement from ICICI Bank.",
        })
    );
    assert_eq!(
        s.read(file.clone(), &[("bank", "hdfc")]).await["statement"]["bank"],
        "hdfc"
    );
    assert_eq!(
        s.upload(file, &[("bank", "gringotts")]).await.status_code(),
        422
    );
    let junk = s.read(b"not a pdf".to_vec(), &[]).await;
    assert_eq!(junk["problem"]["code"], "damaged");
}

#[tokio::test]
async fn test_uploads_up_to_the_limit_are_read_and_larger_ones_refused() {
    let s = Scene::new("size").await;
    const LIMIT: usize = 5 * 1024 * 1024;
    assert_eq!(
        s.read(vec![b' '; LIMIT], &[]).await["problem"]["code"],
        "damaged"
    );
    for size in [LIMIT + 1, 9 * 1024 * 1024] {
        let refused = s.upload(vec![b' '; size], &[]).await;
        assert_eq!(refused.status_code(), 422);
        assert_eq!(
            refused.json::<Value>()["error"],
            "The file is larger than 5 MB"
        );
    }
}

#[tokio::test]
async fn test_a_reader_that_will_not_start_is_the_servers_fault() {
    let s = Scene::with_reader("none", "/no/such/program".into()).await;
    let answer = s
        .upload(b"%PDF-1.7".to_vec(), &[("password", "TEST0101")])
        .await;
    assert_eq!(answer.status_code(), 500);
    assert_eq!(answer.json::<Value>()["error"], "Internal server error");
}

#[tokio::test]
async fn test_rows_go_only_into_an_account_in_their_currency_and_of_the_user() {
    let s = Scene::new("cur").await;
    let euro = s.account("EUR").await;
    let rows = json!([{ "date": "2026-11-18", "title": "BLUE KETTLE CAFE", "amount": "-210.00" }]);
    let ask = json!({ "account_id": euro, "currency": "INR", "rows": rows });
    let refused = s.post("/api/v1/transactions/import/check", &ask).await;
    assert_eq!(refused.status_code(), 422);
    assert_eq!(
        refused.json::<Value>()["error"],
        "This statement is in INR, but Card is a EUR account"
    );

    let stranger = Scene::new("oth").await;
    let refused = stranger
        .post("/api/v1/transactions/import/check", &ask)
        .await;
    assert!(
        refused.status_code().is_client_error(),
        "{}",
        refused.text()
    );

    let many = vec![rows[0].clone(); 1001];
    let inr = s.account("INR").await;
    let ask = json!({ "account_id": inr, "currency": "INR", "rows": many });
    let refused = s.post("/api/v1/transactions/import/check", &ask).await;
    assert_eq!(refused.status_code(), 422);
}

#[tokio::test]
async fn test_a_row_from_today_is_not_in_the_future() {
    let s = Scene::new("day").await;
    let inr = s.account("INR").await;
    let today = chrono::Utc::now().date_naive();
    let rows = json!([{ "date": today, "title": "BLUE KETTLE CAFE", "amount": "-210.00" }]);
    let ask = json!({ "account_id": inr, "currency": "INR", "rows": rows });
    let checked: Value = s
        .post("/api/v1/transactions/import/check", &ask)
        .await
        .json();
    assert_eq!(
        checked["data"]["transactions"][0]["is_valid"], true,
        "{checked}"
    );
}
