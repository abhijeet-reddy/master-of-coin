//! Investment accounts valued by units x market price (#418, part 1 of #379).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::v2_helpers::*;
use crate::common::*;
use async_trait::async_trait;
use axum_test::{TestResponse, TestServer};
use bigdecimal::BigDecimal;
use chrono::{Days, Duration, NaiveDate, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    models::holding::{Instrument, InstrumentMatch, MarketPrice},
    repositories::{market_price, unit_value::is_old},
    schema::{background_jobs, market_prices, price_checks, price_source_keys},
    services::{
        price_service::{PriceService, last_close_day, queue_daily_refresh, typed_as_symbol},
        price_source::{DailyClose, PriceSource, PriceSourceError, PriceSources},
    },
    types::{HoldingKind, JobType, PriceSourceType},
};
use serde_json::{Value, json};
use uuid::Uuid;

const KEY: &str = "a-key-only-this-test-knows";

type Answer = Result<Vec<(NaiveDate, &'static str)>, PriceSourceError>;

/// A price source that answers what the test tells it to.
struct FakeSource {
    source: PriceSourceType,
    answers: Mutex<HashMap<String, Answer>>,
    asked: Mutex<Vec<String>>,
}

impl FakeSource {
    fn new(source: PriceSourceType) -> Arc<Self> {
        Arc::new(Self {
            source,
            answers: Mutex::default(),
            asked: Mutex::default(),
        })
    }

    fn answer(&self, symbol: &str, answer: Answer) {
        self.answers
            .lock()
            .unwrap()
            .insert(symbol.to_string(), answer);
    }

    fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

#[async_trait]
impl PriceSource for FakeSource {
    fn source(&self) -> PriceSourceType {
        self.source
    }

    async fn daily_closes(
        &self,
        key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        assert_eq!(key, KEY, "asked with the key the user stored");
        self.asked.lock().unwrap().push(instrument.symbol.clone());
        let answers = self.answers.lock().unwrap();
        let rows = answers
            .get(&instrument.symbol)
            .cloned()
            .unwrap_or(Err(PriceSourceError::NotCovered))?;
        Ok(rows
            .into_iter()
            .filter(|(day, _)| *day >= from)
            .map(|(day, price)| DailyClose {
                day,
                price: dec_str(price),
            })
            .collect())
    }

    async fn search(&self, _: &str, query: &str) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        self.asked.lock().unwrap().push(format!("search {query}"));
        Ok(vec![InstrumentMatch {
            symbol: "NWND".to_string(),
            exchange: "US".to_string(),
            name: "Northwind Inc".to_string(),
            kind: HoldingKind::Stock,
            price_currency: "USD".to_string(),
        }])
    }

    async fn check_key(&self, key: &str) -> Result<(), PriceSourceError> {
        if key == KEY {
            Ok(())
        } else {
            Err(PriceSourceError::KeyRefused)
        }
    }
}

pub(super) struct Fixture {
    pub(super) server: TestServer,
    user: TestUser,
    eodhd: Arc<FakeSource>,
    alpha: Arc<FakeSource>,
}

pub(super) fn today() -> NaiveDate {
    Utc::now().date_naive()
}

pub(super) fn days_ago(days: u64) -> NaiveDate {
    today() - Days::new(days)
}

/// The day of the newest closing price a stock can have.
fn last_close() -> NaiveDate {
    last_close_day(HoldingKind::Stock, today())
}

pub(super) fn stock(symbol: &str, units: &str, currency: &str) -> Value {
    json!({"symbol": symbol, "exchange": "US", "name": format!("{symbol} Inc"), "kind": "STOCK",
           "price_currency": currency, "units": units})
}

impl Fixture {
    async fn without_key(label: &str) -> Self {
        let eodhd = FakeSource::new(PriceSourceType::Eodhd);
        let alpha = FakeSource::new(PriceSourceType::AlphaVantage);
        let sources: PriceSources = vec![eodhd.clone(), alpha.clone()];
        let server = create_test_server_with_state(|state| {
            state.price_sources = Arc::new(sources);
        })
        .await;
        let user = new_user(&server, label).await;
        Self {
            server,
            user,
            eodhd,
            alpha,
        }
    }

    pub(super) async fn new(label: &str) -> Self {
        let f = Self::without_key(label).await;
        f.add_key("EODHD").await;
        // 50.00 on the last trading day, 40.00 for months before.
        f.eodhd.answer(
            "NWND",
            Ok(vec![(days_ago(200), "40"), (last_close(), "50")]),
        );
        f
    }

    async fn add_key(&self, source: &str) {
        let response = self
            .put(
                &format!("/price-sources/{source}"),
                json!({ "api_key": KEY }),
            )
            .await;
        assert_status(&response, 200);
    }

    pub(super) async fn get(&self, path: &str) -> Value {
        let response = self.try_get(path).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    async fn try_get(&self, path: &str) -> TestResponse {
        get_authenticated(&self.server, &format!("/api/v1{path}"), self.user.token()).await
    }

    pub(super) async fn post(&self, path: &str, body: Value) -> TestResponse {
        post_authenticated(
            &self.server,
            &format!("/api/v1{path}"),
            self.user.token(),
            &body,
        )
        .await
    }

    pub(super) async fn put(&self, path: &str, body: Value) -> TestResponse {
        put_authenticated(
            &self.server,
            &format!("/api/v1{path}"),
            self.user.token(),
            &body,
        )
        .await
    }

    async fn delete(&self, path: &str) -> TestResponse {
        delete_authenticated(&self.server, &format!("/api/v1{path}"), self.user.token()).await
    }

    fn account_body(&self, holdings: Value, cash: &str) -> Value {
        json!({"name": "Share plan", "account_type": "INVESTMENT", "currency": "EUR",
               "units": {"cash": cash, "holdings": holdings}})
    }

    /// An account with these holdings; returns its id.
    pub(super) async fn account(&self, holdings: Value, cash: &str) -> String {
        let response = self
            .post("/accounts", self.account_body(holdings, cash))
            .await;
        assert_status(&response, 201);
        str_of(&extract_json::<Value>(response), "id").to_string()
    }

    /// The account of the issue: 10 units at 50.00 and 25.00 cash.
    pub(super) async fn ten_units(&self) -> String {
        self.account(json!([stock("NWND", "10", "EUR")]), "25.00")
            .await
    }

    pub(super) async fn balance(&self, id: &str) -> f64 {
        self.get(&format!("/accounts/{id}")).await["balance"]
            .as_f64()
            .unwrap()
    }

    pub(super) async fn holdings(&self, id: &str) -> Value {
        self.get(&format!("/accounts/{id}/holdings")).await
    }

    pub(super) async fn holding_id(&self, id: &str) -> String {
        str_of(&self.holdings(id).await["holdings"][0], "id").to_string()
    }

    pub(super) async fn change(&self, id: &str, body: Value) -> TestResponse {
        self.post(&format!("/accounts/{id}/holding-changes"), body)
            .await
    }

    async fn refresh(&self, id: &str) -> Value {
        let response = self
            .post(&format!("/accounts/{id}/prices/refresh"), json!({}))
            .await;
        assert_status(&response, 200);
        extract_json(response)
    }

    /// As if `days` had passed since the prices were fetched.
    fn let_days_pass(&self, days: i32) {
        let mut conn = get_test_db_pool().get().unwrap();
        diesel::update(price_checks::table.filter(price_checks::user_id.eq(self.user.id())))
            .set(price_checks::checked_at.eq(Utc::now() - Duration::days(days.into())))
            .execute(&mut conn)
            .unwrap();
        // Newest day last, so no row lands on one that hasn't moved yet.
        let days_stored: Vec<NaiveDate> = market_prices::table
            .filter(market_prices::user_id.eq(self.user.id()))
            .order(market_prices::day)
            .select(market_prices::day)
            .distinct()
            .load(&mut conn)
            .unwrap();
        for day in days_stored {
            diesel::update(
                market_prices::table
                    .filter(market_prices::user_id.eq(self.user.id()))
                    .filter(market_prices::day.eq(day)),
            )
            .set(market_prices::day.eq(day - Duration::days(days.into())))
            .execute(&mut conn)
            .unwrap();
        }
    }

    pub(super) async fn transactions(&self) -> usize {
        let list = self.get("/transactions?limit=100").await;
        list.as_array()
            .unwrap_or_else(|| panic!("a list of transactions, got {list}"))
            .len()
    }

    pub(super) async fn analytics(&self) -> Value {
        let year = today().format("%Y");
        json!([
            self.get("/analytics/monthly").await,
            self.get(&format!(
                "/analytics/category-breakdown?from={year}-01-01&to={year}-12-31"
            ))
            .await
        ])
    }

    fn prices(&self, sources: PriceSources) -> PriceService {
        PriceService::new(get_test_db_pool(), Arc::new(sources), None)
    }
}

pub(super) fn error_of(response: TestResponse) -> String {
    str_of(&extract_json::<Value>(response), "error").to_string()
}

// ---------------------------------------------------------------- the value

#[tokio::test]
async fn test_ten_units_at_fifty_and_cash_are_worth_525_everywhere() {
    let f = Fixture::new("units525").await;
    let id = f.ten_units().await;

    let account = f.get(&format!("/accounts/{id}")).await;
    assert_eq!(account["balance"], json!(525.0));
    assert_eq!(account["value_method"], "UNITS");
    assert_eq!(account["price_day"], json!(last_close().to_string()));
    assert_eq!(account["price_old"], false);

    assert_eq!(f.get("/accounts").await[0]["balance"], json!(525.0));
    let summary = f.get("/accounts/summary").await;
    assert_eq!(dec(&summary, "net"), dec_str("525"));
    assert_eq!(summary["accounts"][0]["balance"], json!(525.0));
    let net_worth = f.get("/analytics/net-worth").await;
    assert_eq!(dec(&net_worth, "total"), dec_str("525"));

    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view, "total"), "525.00");
    assert_eq!(str_of(&view, "cash"), "25.00");
    let holding = &view["holdings"][0];
    assert_eq!(str_of(holding, "units"), "10");
    assert_eq!(str_of(holding, "price"), "50");
    assert_eq!(str_of(holding, "value"), "500.00");
    assert_eq!(str_of(holding, "price_source"), "EODHD");
    assert_eq!(f.transactions().await, 0, "nothing is booked");
}

#[tokio::test]
async fn test_the_value_follows_the_price_without_income_or_spending() {
    let f = Fixture::new("follow").await;
    let id = f.ten_units().await;
    f.let_days_pass(5);
    assert_eq!(f.balance(&id).await, 525.0);
    let (booked, figures) = (f.transactions().await, f.analytics().await);

    f.eodhd.answer("NWND", Ok(vec![(last_close(), "62.50")]));
    let report = f.refresh(&id).await;
    assert_eq!(report["summary"]["updated"], 1);

    assert_eq!(f.balance(&id).await, 650.0);
    assert_eq!(f.transactions().await, booked);
    assert_eq!(
        f.analytics().await,
        figures,
        "a price move is no income or spending"
    );
}

#[tokio::test]
async fn test_a_price_in_another_currency_is_converted() {
    let f = Fixture::new("usd").await;
    f.eodhd.answer("NWND", Ok(vec![(last_close(), "62.50")]));
    // The mock rate is 1.08 dollars for a euro: 10 x 62.50 / 1.08 = 578.70.
    let id = f
        .account(json!([stock("NWND", "10", "USD")]), "25.00")
        .await;
    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view["holdings"][0], "value"), "578.70");
    assert_eq!(str_of(&view["holdings"][0], "price_currency"), "USD");
    assert_eq!(str_of(&view, "total"), "603.70");
    assert_eq!(f.balance(&id).await, 603.7);
}

#[tokio::test]
async fn test_a_london_price_in_pence_is_counted_in_pounds() {
    let f = Fixture::new("pence").await;
    f.eodhd.answer("VOD", Ok(vec![(last_close(), "97.42")]));
    let response = f
        .post(
            "/accounts",
            json!({"name": "London", "account_type": "INVESTMENT", "currency": "GBP",
                   "units": {"holdings": [{"symbol": "VOD", "exchange": "LSE", "kind": "STOCK",
                                           "price_currency": "GBX", "units": "100"}]}}),
        )
        .await;
    assert_status(&response, 201);
    let account: Value = extract_json(response);
    let id = str_of(&account, "id");
    assert_eq!(account["balance"], json!(97.42));
    let view = f.holdings(id).await;
    assert_eq!(str_of(&view["holdings"][0], "price"), "0.9742");
    assert_eq!(str_of(&view["holdings"][0], "price_currency"), "GBP");

    // A price typed in pounds means pounds.
    let holding = f.holding_id(id).await;
    let typed = f
        .put(
            &format!("/holdings/{holding}/price"),
            json!({"price": "1.05"}),
        )
        .await;
    assert_status(&typed, 200);
    let view: Value = extract_json(typed);
    assert_eq!(str_of(&view["holdings"][0], "price"), "1.05");
    assert_eq!(str_of(&view, "total"), "105.00");
}

// --------------------------------------------------------------- old prices

#[tokio::test]
async fn test_a_failed_refresh_keeps_the_last_price_and_marks_it_old() {
    let f = Fixture::new("failed").await;
    let id = f.ten_units().await;
    f.let_days_pass(9);
    f.eodhd.answer("NWND", Err(PriceSourceError::Unavailable));

    let report = f.refresh(&id).await;
    assert_eq!(report["summary"]["failed"], 1);
    assert_eq!(
        str_of(&report["symbols"][0], "error"),
        "EODHD did not answer."
    );
    let account = f.get(&format!("/accounts/{id}")).await;
    assert_eq!(account["balance"], json!(525.0), "never 0");
    assert_eq!(account["price_old"], true);
    let holding = &f.holdings(&id).await["holdings"][0];
    assert_eq!(holding["price_old"], true);
    assert_eq!(str_of(holding, "price_error"), "EODHD did not answer.");

    // Once it answers again, both marks go.
    f.eodhd.answer("NWND", Ok(vec![(last_close(), "51")]));
    f.refresh(&id).await;
    let holding = &f.holdings(&id).await["holdings"][0];
    assert_eq!(holding["price_old"], false);
    assert_eq!(holding["price_error"], Value::Null);
    assert_eq!(f.balance(&id).await, 535.0);
}

#[test]
fn test_when_a_price_is_old() {
    let day = |d| NaiveDate::from_ymd_opt(2026, 5, d).unwrap();
    // 15 May 2026 is a Friday.
    assert!(!is_old(HoldingKind::Stock, day(15), day(19)));
    assert!(is_old(HoldingKind::Stock, day(15), day(20)));
    assert!(!is_old(HoldingKind::Crypto, day(15), day(17)));
    assert!(is_old(HoldingKind::Crypto, day(15), day(18)));
}

#[test]
fn test_the_last_day_with_a_closing_price() {
    let day = |d| NaiveDate::from_ymd_opt(2026, 5, d).unwrap();
    for (today, expected) in [(16, 15), (17, 15), (18, 15), (19, 18)] {
        assert_eq!(
            last_close_day(HoldingKind::Stock, day(today)),
            day(expected)
        );
    }
    assert_eq!(last_close_day(HoldingKind::Crypto, day(18)), day(17));
}

#[tokio::test]
async fn test_a_price_dated_today_is_still_moving_and_not_stored() {
    let f = Fixture::new("today").await;
    f.eodhd.answer(
        "BTC-EUR",
        Ok(vec![(days_ago(1), "48000"), (today(), "49123.45")]),
    );
    let id = f
        .account(
            json!([{"symbol": "BTC-EUR", "exchange": "CC", "kind": "CRYPTO",
                    "price_currency": "EUR", "units": "0.015"}]),
            "0",
        )
        .await;
    assert_eq!(f.balance(&id).await, 720.0);
    let holding = &f.holdings(&id).await["holdings"][0];
    assert_eq!(str_of(holding, "price_day"), days_ago(1).to_string());
    assert_eq!(str_of(holding, "units"), "0.015");
}

#[tokio::test]
async fn test_a_typed_price_counts_until_a_newer_one_is_fetched() {
    let f = Fixture::new("typed").await;
    let id = f.ten_units().await;
    let holding = f.holding_id(&id).await;
    let typed = f
        .put(
            &format!("/holdings/{holding}/price"),
            json!({"price": "55.5"}),
        )
        .await;
    assert_status(&typed, 200);
    let view = &f.holdings(&id).await["holdings"][0];
    assert_eq!(str_of(view, "price_source"), "USER");
    assert_eq!(f.balance(&id).await, 580.0);

    // The same day's refresh has only older prices.
    f.refresh(&id).await;
    assert_eq!(f.balance(&id).await, 580.0);
    f.let_days_pass(5);
    f.eodhd.answer("NWND", Ok(vec![(last_close(), "60")]));
    f.refresh(&id).await;
    assert_eq!(f.balance(&id).await, 625.0);

    for price in ["0", "-1"] {
        let refused = f
            .put(
                &format!("/holdings/{holding}/price"),
                json!({ "price": price }),
            )
            .await;
        assert_status(&refused, 422);
    }
}

// --------------------------------------------------------- the price sources

#[tokio::test]
async fn test_each_symbol_is_asked_for_once() {
    let f = Fixture::new("calls").await;
    let id = f.ten_units().await;
    assert_eq!(f.eodhd.take_asked(), ["NWND"]);
    f.refresh(&id).await;
    assert_eq!(
        f.refresh(&id).await["summary"]["up_to_date"],
        1,
        "the latest closing price is stored"
    );
    assert!(f.eodhd.take_asked().is_empty());
}

/// Every write of the web app is rehearsed first (#114), and the free plan has 20 calls.
#[tokio::test]
async fn test_a_rehearsed_request_asks_only_once() {
    let f = Fixture::new("rehearse").await;
    let response = f
        .server
        .post("/api/v1/accounts")
        .add_header("Authorization", format!("Bearer {}", f.user.token()))
        .add_header("X-External-Writes", "ask")
        .json(&f.account_body(json!([stock("NWND", "10", "EUR")]), "25"))
        .await;
    assert_status(&response, 201);
    let account: Value = extract_json(response);
    assert_eq!(
        account["balance"],
        json!(525.0),
        "the rehearsal's stand-in price is gone"
    );
    assert_eq!(f.eodhd.take_asked(), ["NWND"]);

    f.let_days_pass(5);
    f.eodhd.answer("NWND", Ok(vec![(last_close(), "60")]));
    let id = str_of(&account, "id");
    let response = f
        .server
        .post(&format!("/api/v1/accounts/{id}/prices/refresh"))
        .add_header("Authorization", format!("Bearer {}", f.user.token()))
        .add_header("X-External-Writes", "ask")
        .await;
    assert_status(&response, 200);
    assert_eq!(f.eodhd.take_asked(), ["NWND"]);
    assert_eq!(f.balance(id).await, 625.0);
}

#[tokio::test]
async fn test_the_second_source_steps_in() {
    let f = Fixture::new("fallback").await;
    f.add_key("ALPHA_VANTAGE").await;
    f.eodhd.answer("NWND", Err(PriceSourceError::LimitReached));
    f.alpha.answer("NWND", Ok(vec![(last_close(), "50")]));
    f.alpha.answer("ACME", Ok(vec![(last_close(), "7")]));
    let id = f
        .account(
            json!([stock("ACME", "1", "EUR"), stock("NWND", "10", "EUR")]),
            "0",
        )
        .await;
    assert_eq!(f.balance(&id).await, 507.0);
    let view = f.holdings(&id).await;
    assert_eq!(
        str_of(&view["holdings"][0], "price_source"),
        "ALPHA_VANTAGE"
    );

    // Out of calls means out of calls for every symbol, so the source is asked once.
    f.let_days_pass(5);
    f.eodhd.answer("ACME", Err(PriceSourceError::LimitReached));
    f.eodhd.take_asked();
    let report = f.refresh(&id).await;
    assert_eq!(report["summary"]["updated"], 2);
    assert_eq!(f.eodhd.take_asked(), ["ACME"]);
}

#[tokio::test]
async fn test_a_key_is_checked_stored_encrypted_and_never_shown() {
    let f = Fixture::without_key("keys").await;
    let refused = f
        .put("/price-sources/EODHD", json!({"api_key": "wrong"}))
        .await;
    assert_status(&refused, 422);
    assert_eq!(error_of(refused), "EODHD did not accept your key.");
    assert_eq!(f.get("/price-sources").await[0]["has_key"], false);

    f.add_key("EODHD").await;
    let sources = f.get("/price-sources").await;
    assert_eq!(sources[0]["has_key"], true);
    assert_eq!(sources[1]["has_key"], false);
    assert!(!sources.to_string().contains(KEY));
    let stored: String = price_source_keys::table
        .filter(price_source_keys::user_id.eq(f.user.id()))
        .select(price_source_keys::encrypted_key)
        .first(&mut get_test_db_pool().get().unwrap())
        .unwrap();
    assert!(!stored.contains(KEY));

    assert_status(&f.delete("/price-sources/EODHD").await, 204);
    assert_status(&f.delete("/price-sources/EODHD").await, 404);
    assert_status(
        &f.put("/price-sources/USER", json!({"api_key": KEY})).await,
        404,
    );
}

#[tokio::test]
async fn test_without_a_key_prices_are_typed() {
    let f = Fixture::without_key("nokey").await;
    let refused = f
        .post(
            "/accounts",
            f.account_body(json!([stock("NWND", "10", "EUR")]), "25"),
        )
        .await;
    assert_status(&refused, 422);
    assert!(error_of(refused).contains("Add a price source key in Settings"));
    assert_eq!(
        f.get("/accounts").await,
        json!([]),
        "no half-made account is left"
    );

    let mut typed = stock("NWND", "10", "EUR");
    typed["price"] = json!("50");
    let id = f.account(json!([typed]), "25").await;
    assert_eq!(f.balance(&id).await, 525.0);
    let report = f.refresh(&id).await;
    assert_eq!(report["summary"]["by_hand"], 1);
    assert_eq!(report["summary"]["failed"], 0);
    assert_eq!(f.holdings(&id).await["has_price_key"], false);
}

#[tokio::test]
async fn test_search_uses_one_call_and_still_offers_what_was_typed() {
    let f = Fixture::new("search").await;
    let found = f.get("/instruments/search?q=northwind").await;
    assert_eq!(str_of(&found["matches"][0], "symbol"), "NWND");
    assert_eq!(str_of(&found["typed"][0], "symbol"), "NORTHWIND");
    assert_eq!(f.eodhd.take_asked(), ["search northwind"]);

    let bare = Fixture::without_key("nosearch").await;
    let found = bare.get("/instruments/search?q=amzn").await;
    assert_eq!(found["matches"], json!([]));
    assert_eq!(str_of(&found["typed"][0], "symbol"), "AMZN");
    assert_eq!(str_of(&found["typed"][0], "price_currency"), "USD");
    assert!(str_of(&found, "note").contains("Add an EODHD key"));
}

#[test]
fn test_what_was_typed_is_read_as_a_symbol() {
    let read = |text: &str| -> Vec<String> {
        typed_as_symbol(text)
            .into_iter()
            .map(|m| {
                let kind = m.kind.as_str();
                format!("{}.{} {kind} {}", m.symbol, m.exchange, m.price_currency)
            })
            .collect()
    };
    assert_eq!(
        read(" amzn "),
        [
            "AMZN.US STOCK USD",
            "AMZN.US FUND USD",
            "AMZN-USD.CC CRYPTO USD"
        ]
    );
    assert_eq!(read("brk.b")[0], "BRK-B.US STOCK USD");
    assert_eq!(read("BTC-EUR.CC"), ["BTC-EUR.CC CRYPTO EUR"]);
    assert_eq!(read("btc.cc"), ["BTC-USD.CC CRYPTO USD"]);
    assert_eq!(read("sap.xetra")[0], "SAP.XETRA STOCK EUR");
    assert_eq!(read("vod.lse")[0], "VOD.LSE STOCK GBX");
    assert!(read("two words").is_empty());
    assert!(read("../../etc").is_empty());
}

#[tokio::test]
async fn test_the_price_and_value_shown_before_saving() {
    let f = Fixture::new("preview").await;
    let price = f
        .get("/instruments/price?symbol=nwnd&exchange=US&kind=STOCK&price_currency=EUR")
        .await;
    assert_eq!(str_of(&price, "price"), "50");
    assert_eq!(price["problem"], Value::Null);
    let value = f
        .get("/instruments/value?units=10&price=50&price_currency=EUR&cash=25&currency=EUR")
        .await;
    assert_eq!(str_of(&value, "value"), "500.00");
    assert_eq!(str_of(&value, "total"), "525.00");
    // Saving uses the price that was shown.
    f.eodhd.take_asked();
    f.ten_units().await;
    assert!(f.eodhd.take_asked().is_empty());

    let none = f
        .get("/instruments/price?symbol=NOPE&exchange=US&kind=STOCK&price_currency=USD")
        .await;
    assert_eq!(none["price"], Value::Null);
    assert_eq!(
        str_of(&none, "problem"),
        "EODHD has no prices for this symbol on your plan."
    );
    let bad = f
        .try_get("/instruments/price?symbol=..%2Fuser&exchange=US&kind=STOCK&price_currency=USD")
        .await;
    assert_status(&bad, 422);
}

// ------------------------------------------------------------ dated changes

#[tokio::test]
async fn test_buying_selling_and_correcting_are_dated_and_listed() {
    let f = Fixture::new("changes").await;
    let id = f.ten_units().await;
    let holding = f.holding_id(&id).await;
    let day = today().to_string();

    let sold = f
        .change(
            &id,
            json!({"kind": "SELL", "holding_id": holding, "units": "4", "day": day, "cash": "200"}),
        )
        .await;
    assert_status(&sold, 201);
    assert_eq!(str_of(&extract_json::<Value>(sold), "total"), "525.00");

    // Paid from another account: only the units move.
    let bought = f
        .change(
            &id,
            json!({"kind": "BUY", "holding_id": holding, "units": "0.5", "day": day}),
        )
        .await;
    assert_status(&bought, 201);
    assert_eq!(f.balance(&id).await, 6.5 * 50.0 + 225.0);

    let corrected = f
        .change(
            &id,
            json!({"kind": "CORRECTION", "holding_id": holding, "units": "8", "day": day}),
        )
        .await;
    assert_status(&corrected, 201);
    // The cash is the new total, not an amount to add.
    let cash = f
        .change(&id, json!({"kind": "CASH", "cash": "40.00", "day": day}))
        .await;
    assert_status(&cash, 201);
    let again = f
        .change(&id, json!({"kind": "CASH", "cash": "40.00", "day": day}))
        .await;
    assert_status(&again, 201);

    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view, "cash"), "40.00");
    assert_eq!(str_of(&view, "total"), "440.00");
    let listed: Vec<(&str, &str, &str)> = view["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                str_of(c, "kind"),
                str_of(c, "units"),
                str_of(c, "cash_amount"),
            )
        })
        .collect();
    assert_eq!(
        listed[..4],
        [
            ("CASH", "0", "-185.00"),
            ("CORRECTION", "1.5", "0.00"),
            ("BUY", "0.5", "0.00"),
            ("SELL", "-4", "200.00"),
        ],
        "newest first, and the total that was already right is not listed"
    );
    assert_eq!(f.transactions().await, 0);
}

#[tokio::test]
async fn test_no_day_ends_with_fewer_than_zero_units() {
    let f = Fixture::new("oversell").await;
    let id = f.ten_units().await;
    let holding = f.holding_id(&id).await;
    let sell = |units: &str, day: NaiveDate| json!({"kind": "SELL", "holding_id": holding, "units": units, "day": day.to_string()});
    let refused = f.change(&id, sell("10.5", today())).await;
    assert_status(&refused, 422);
    assert_eq!(
        error_of(refused),
        "You held 10 on that day. Enter that or less."
    );
    // Before the units were there.
    assert_status(&f.change(&id, sell("1", days_ago(30))).await, 422);
    assert_status(&f.change(&id, sell("1", today() + Days::new(3))).await, 422);
    assert_status(&f.change(&id, sell("0", today())).await, 422);
    assert_status(&f.change(&id, sell("-3", today())).await, 422);

    // Two at once cannot both sell the last units.
    let (a, b) = tokio::join!(
        f.change(&id, sell("10", today())),
        f.change(&id, sell("10", today()))
    );
    let mut statuses = [a.status_code().as_u16(), b.status_code().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [201, 422]);
    assert_eq!(f.balance(&id).await, 25.0);
}

#[tokio::test]
async fn test_a_change_dated_back_corrects_the_history() {
    let f = Fixture::new("backdate").await;
    let id = f.ten_units().await;
    let holding = f.holding_id(&id).await;
    let bought = f
        .change(
            &id,
            json!({"kind": "BUY", "holding_id": holding, "units": "2",
                   "day": days_ago(30).to_string()}),
        )
        .await;
    assert_status(&bought, 201);
    assert_eq!(f.balance(&id).await, 625.0);

    let history = f
        .get(&format!("/accounts/{id}/value-history?days=90"))
        .await;
    let points = history["points"].as_array().unwrap();
    assert_eq!(str_of(&points[0], "day"), days_ago(30).to_string());
    assert_eq!(points.len(), 31);
    // 2 units at the 40.00 of that time, then 12 at 50.00 and the cash.
    assert_eq!(str_of(&points[0], "value"), "80.00");
    assert_eq!(str_of(&points[30], "value"), "625.00");

    // Net worth over time says the same: weekly from the first day, and today.
    let net_worth = f
        .get(&format!(
            "/analytics/net-worth-history?from={}&to={}&interval=week",
            days_ago(30),
            today()
        ))
        .await;
    let series = net_worth.as_array().unwrap();
    assert_eq!(series.len(), 6, "{net_worth}");
    for point in series {
        let ours = points
            .iter()
            .find(|ours| ours["day"] == point["date"])
            .unwrap();
        assert_eq!(dec(point, "total"), dec(ours, "value"), "{point}");
    }
}

#[tokio::test]
async fn test_a_transfer_moves_the_cash() {
    let f = Fixture::new("transfer").await;
    let id = f.ten_units().await;
    let now = Utc::now().to_rfc3339();
    create_tx(&f.server, f.user.token(), &id, -10.0, &now, None).await;
    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view, "cash"), "15.00");
    assert_eq!(str_of(&view, "total"), "515.00");
    // A corrected total counts the transfer in.
    let cash = f
        .change(
            &id,
            json!({"kind": "CASH", "cash": "40", "day": today().to_string()}),
        )
        .await;
    assert_eq!(str_of(&extract_json::<Value>(cash), "cash"), "40.00");
}

#[tokio::test]
async fn test_adding_and_removing_a_holding() {
    let f = Fixture::new("add").await;
    let id = f.ten_units().await;
    f.eodhd.answer("ACME", Ok(vec![(last_close(), "20")]));
    let mut body = stock("ACME", "3", "EUR");
    body["day"] = json!(today().to_string());
    body["cash"] = json!("25");
    let added = f
        .post(&format!("/accounts/{id}/holdings"), body.clone())
        .await;
    assert_status(&added, 201);
    let view: Value = extract_json(added);
    assert_eq!(str_of(&view, "total"), "560.00");
    assert_eq!(str_of(&view, "cash"), "0.00");

    // The same symbol again adds to it; in another currency it can't be the same thing.
    let mut more = stock("ACME", "1", "EUR");
    more["day"] = body["day"].clone();
    let added = f.post(&format!("/accounts/{id}/holdings"), more).await;
    let view: Value = extract_json(added);
    assert_eq!(view["holdings"].as_array().unwrap().len(), 2);
    let mut other = stock("ACME", "1", "USD");
    other["day"] = body["day"].clone();
    assert_status(
        &f.post(&format!("/accounts/{id}/holdings"), other).await,
        422,
    );

    let acme = view["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["symbol"] == "ACME")
        .map(|h| str_of(h, "id"))
        .unwrap();
    let removed = f.delete(&format!("/holdings/{acme}")).await;
    assert_status(&removed, 200);
    let view: Value = extract_json(removed);
    assert_eq!(str_of(&view, "total"), "525.00", "the cash it cost is back");
    assert!(!view["changes"].to_string().contains("ACME"));
}

// ------------------------------------------------------ switching the method

#[tokio::test]
async fn test_switching_keeps_the_history_and_todays_value() {
    let f = Fixture::new("switch").await;
    let token = f.user.token();
    let account = create_account(&f.server, token, "Broker", "INVESTMENT", "EUR").await;
    let id = str_of(&account, "id").to_string();
    assert_eq!(account["value_method"], "LEDGER");
    assert_eq!(account["valued_since"], Value::Null);
    let never = f.try_get(&format!("/accounts/{id}/value-history")).await;
    assert_status(&never, 404);
    let then = (Utc::now() - Duration::days(40)).to_rfc3339();
    create_tx(&f.server, token, &id, 300.0, &then, None).await;

    let method = format!("/accounts/{id}/value-method");
    let units = json!({"method": "UNITS",
                       "units": {"cash": "25", "holdings": [stock("NWND", "10", "EUR")]}});
    assert_status(&f.put(&method, units.clone()).await, 200);
    assert_eq!(f.balance(&id).await, 525.0);
    assert_eq!(f.transactions().await, 1, "the switch books nothing");
    assert_status(&f.put(&method, units.clone()).await, 422);

    let history = f
        .get(&format!("/accounts/{id}/value-history?days=60"))
        .await;
    let points = history["points"].as_array().unwrap();
    assert_eq!(points.len(), 41, "starts with the first transaction");
    assert_eq!(str_of(&points[39], "value"), "300.00");
    assert_eq!(str_of(&points[40], "value"), "525.00");

    // The day before the switch belongs to the other method.
    let holding = f.holding_id(&id).await;
    let refused = f
        .change(
            &id,
            json!({"kind": "BUY", "holding_id": holding, "units": "1",
                   "day": days_ago(1).to_string()}),
        )
        .await;
    assert_status(&refused, 422);
    assert!(error_of(refused).starts_with("This account has been valued by units since"));

    // And back: today's value stays, and "Update value" works again.
    assert_status(&f.put(&method, json!({"method": "LEDGER"})).await, 200);
    assert_eq!(f.balance(&id).await, 525.0);
    assert_eq!(f.transactions().await, 1);
    let updated = f
        .put(&format!("/accounts/{id}/balance"), json!({"balance": 600}))
        .await;
    assert_status(&updated, 200);
    assert_eq!(f.balance(&id).await, 600.0);
    let since = &f.get(&format!("/accounts/{id}")).await["valued_since"];
    assert_eq!(*since, json!(today().to_string()));
    let view = f.holdings(&id).await;
    assert_eq!(view["holdings"], json!([]));
    assert_eq!(
        view["changes"].as_array().unwrap().len(),
        2,
        "what was held before the switch is still listed"
    );

    // Units once more: a new start, the old changes stay.
    assert_status(&f.put(&method, units).await, 200);
    assert_eq!(f.balance(&id).await, 525.0);
}

#[tokio::test]
async fn test_units_exclude_the_other_two_methods() {
    let f = Fixture::new("exclude").await;
    let id = f.ten_units().await;
    let refused = f
        .put(&format!("/accounts/{id}/balance"), json!({"balance": 600}))
        .await;
    assert_status(&refused, 422);
    let connect = json!({"account_id": id, "provider_type": "TRADING_212",
                         "api_key": "k", "api_secret": "s"});
    let refused = f.post("/investment-providers", connect).await;
    assert_status(&refused, 422);
    assert!(error_of(refused).contains("valued by its units"));
    for body in [
        json!({"currency": "USD"}),
        json!({"account_type": "SAVINGS"}),
    ] {
        assert_status(&f.put(&format!("/accounts/{id}"), body).await, 422);
    }
    let renamed = f
        .put(
            &format!("/accounts/{id}"),
            json!({"name": "Renamed", "currency": "EUR", "account_type": "INVESTMENT"}),
        )
        .await;
    assert_status(&renamed, 200);
    assert_eq!(f.balance(&id).await, 525.0);

    // Only investment accounts, and no opening balance beside the units.
    for (account_type, opening) in [("SAVINGS", 0), ("INVESTMENT", 10)] {
        let mut body = f.account_body(json!([stock("NWND", "1", "EUR")]), "0");
        body["account_type"] = json!(account_type);
        body["initial_balance"] = json!(opening);
        assert_status(&f.post("/accounts", body).await, 422);
    }
}

#[tokio::test]
async fn test_another_users_account_and_holding_are_not_found() {
    let f = Fixture::new("owner").await;
    let id = f.ten_units().await;
    let holding = f.holding_id(&id).await;
    let other = new_user(&f.server, "stranger").await;
    let token = other.token();
    for path in ["holdings", "value-history"] {
        let path = format!("/api/v1/accounts/{id}/{path}");
        assert_status(&get_authenticated(&f.server, &path, token).await, 404);
    }
    for (path, body) in [
        ("prices/refresh", json!({})),
        (
            "holding-changes",
            json!({"kind": "CASH", "cash": "1", "day": today().to_string()}),
        ),
    ] {
        let path = format!("/api/v1/accounts/{id}/{path}");
        assert_status(
            &post_authenticated(&f.server, &path, token, &body).await,
            404,
        );
    }
    let path = format!("/api/v1/holdings/{holding}");
    assert_status(&delete_authenticated(&f.server, &path, token).await, 404);
    let path = format!("{path}/price");
    assert_status(
        &put_authenticated(&f.server, &path, token, &json!({"price": "1"})).await,
        404,
    );
    assert_eq!(f.balance(&id).await, 525.0);
}

#[tokio::test]
async fn test_an_account_is_created_whole_or_not_at_all() {
    let f = Fixture::new("whole").await;
    let user_id = f.user.id();
    let failure = InjectedWriteFailure::new(
        &get_test_db_pool(),
        "INSERT",
        "holdings",
        &format!(
            "EXISTS (SELECT 1 FROM account_value_periods p JOIN accounts a ON a.id = p.account_id \
             WHERE p.id = NEW.period_id AND a.user_id = '{user_id}')"
        ),
    );
    let response = f
        .post(
            "/accounts",
            f.account_body(json!([stock("NWND", "10", "EUR")]), "25"),
        )
        .await;
    assert_status(&response, 500);
    drop(failure);
    assert_eq!(f.get("/accounts").await, json!([]));
}

// ------------------------------------------------------------ the daily job

#[tokio::test]
async fn test_the_daily_job_is_queued_once_a_day() {
    let f = Fixture::new("daily").await;
    f.ten_units().await;
    let pool = get_test_db_pool();
    let jobs = || {
        background_jobs::table
            .filter(background_jobs::user_id.eq(f.user.id()))
            .filter(background_jobs::job_type.eq(JobType::PriceRefresh))
            .count()
            .get_result::<i64>(&mut get_test_db_pool().get().unwrap())
            .unwrap()
    };
    let at = |hour| today().and_hms_opt(hour, 0, 0).unwrap().and_utc();
    queue_daily_refresh(&pool, at(5)).await.unwrap();
    assert_eq!(jobs(), 0, "too early for yesterday's closing prices");
    // Later than any job this test makes, so the clock of the test run doesn't matter.
    diesel::update(background_jobs::table.filter(background_jobs::user_id.eq(f.user.id())))
        .set(background_jobs::created_at.eq(at(7)))
        .execute(&mut pool.get().unwrap())
        .unwrap();
    queue_daily_refresh(&pool, at(7)).await.unwrap();
    assert_eq!(jobs(), 1);
    diesel::update(background_jobs::table.filter(background_jobs::user_id.eq(f.user.id())))
        .set(background_jobs::created_at.eq(at(7)))
        .execute(&mut pool.get().unwrap())
        .unwrap();
    queue_daily_refresh(&pool, at(8)).await.unwrap();
    assert_eq!(jobs(), 1);
    queue_daily_refresh(&pool, at(7) + Duration::days(1))
        .await
        .unwrap();
    assert_eq!(jobs(), 2);
}

/// What the worker runs, without a key for exchange rates.
#[tokio::test]
async fn test_the_worker_refreshes_every_account_and_reports_missing_rates() {
    let f = Fixture::new("worker").await;
    let id = f.account(json!([stock("NWND", "10", "USD")]), "0").await;
    f.let_days_pass(5);
    f.eodhd.answer("NWND", Ok(vec![(last_close(), "54")]));
    let report = f
        .prices(vec![f.eodhd.clone()])
        .refresh(f.user.id(), None)
        .await
        .unwrap();
    assert_eq!(report.summary.updated, 1);
    assert_eq!(
        serde_json::to_value(&report.stale_rates).unwrap(),
        json!(["USD"])
    );
    assert_eq!(f.balance(&id).await, 500.0, "converted at the rate it had");

    // An archived account keeps its price, and nothing is asked for.
    assert_status(
        &f.post(&format!("/accounts/{id}/archive"), json!({})).await,
        200,
    );
    f.let_days_pass(5);
    f.eodhd.take_asked();
    let report = f
        .prices(vec![f.eodhd.clone()])
        .refresh(f.user.id(), None)
        .await
        .unwrap();
    assert!(report.symbols.is_empty());
    assert!(f.eodhd.take_asked().is_empty());
}

#[tokio::test]
async fn test_a_stored_price_is_replaced_not_doubled() {
    let f = Fixture::new("upsert").await;
    let price = |value: &str| MarketPrice {
        user_id: f.user.id(),
        symbol: "NWND".to_string(),
        exchange: "US".to_string(),
        day: days_ago(3),
        price: dec_str(value),
        source: PriceSourceType::Eodhd,
    };
    let mut conn = get_test_db_pool().get().unwrap();
    market_price::upsert_prices_conn(&mut conn, &[price("1")]).unwrap();
    market_price::upsert_prices_conn(&mut conn, &[price("2")]).unwrap();
    let stored: Vec<BigDecimal> = market_prices::table
        .filter(market_prices::user_id.eq::<Uuid>(f.user.id()))
        .select(market_prices::price)
        .load(&mut conn)
        .unwrap();
    assert_eq!(stored, [dec_str("2")]);
}
