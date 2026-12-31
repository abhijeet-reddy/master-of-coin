//! Zerodha as an investment provider (#425): Kite and Coin accounts on one sign-in.
//!
//! The holdings follow the answers in Zerodha's documentation, the price rows were recorded
//! on 31 Dec 2026 from the NSE, the BSE and AMFI. Units and amounts are made up. Nothing
//! here was checked against a real Zerodha account.

use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};

use super::v2_helpers::*;
use crate::common::*;
use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use axum_test::{TestResponse, TestServer};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    middleware::logging::loggable,
    models::{holding::Instrument, portfolio_sync::PortfolioSyncReport},
    schema::{investment_providers, market_prices, price_checks, zerodha_connections},
    services::{
        portfolio_sync_service::execute_portfolio_sync,
        price_service::{PriceService, last_close_day},
        price_source::{
            Amfi, IndiaExchanges, PriceSource, PriceSourceError, PriceSources,
            india::{DayPrices, FundPrices},
            is_isin,
        },
        zerodha::{
            AppKey, Kite, KiteError, ZerodhaService,
            kite::{checksum, login_url, read_funds, read_shares, session_end},
        },
    },
    types::{CurrencyCode, HoldingKind, ZerodhaProduct},
    utils::oauth_state::{ZerodhaState, create_bank_oauth_state, create_zerodha_state},
};
use serde_json::{Value, json};
use uuid::Uuid;

const API_KEY: &str = "kiteappkey425";
const API_SECRET: &str = "kiteappsecret425";
const CLIENT: &str = "ZX4250";
/// Signs in when used as `request_token`.
const REQUEST_TOKEN: &str = "requesttoken425";

const SHARE: &str = "INE062A01020";
const OTHER_SHARE: &str = "INE721Z01010";
const FUND: &str = "INF879O01027";

// ------------------------------------------------------------------- the fake

/// Zerodha, the two exchanges and AMFI, on one address.
struct Fake {
    url: String,
    state: Mutex<FakeState>,
}

struct FakeState {
    /// Who signs in next.
    client: &'static str,
    /// The token that is accepted now. A new sign-in replaces it.
    token: Option<String>,
    sessions: usize,
    shares: Value,
    funds: Value,
    /// Answer the holdings with this instead.
    broken: Option<(u16, &'static str)>,
    /// The closing price of `SHARE` and the price of `FUND`, on the last trading day.
    share_close: Option<&'static str>,
    fund_close: Option<&'static str>,
    asked: Vec<String>,
}

fn share(isin: &str, ticker: &str, quantity: i64, last_price: f64) -> Value {
    json!({"tradingsymbol": ticker, "exchange": "NSE", "instrument_token": 779521, "isin": isin,
           "product": "CNC", "price": 0, "quantity": quantity, "used_quantity": 0,
           "t1_quantity": 0, "realised_quantity": quantity, "authorised_quantity": 0,
           "opening_quantity": quantity, "collateral_quantity": 0, "collateral_type": "",
           "average_price": 80.5, "last_price": last_price, "close_price": 99.1, "pnl": 1.0})
}

fn fund(isin: &str, quantity: f64, last_price: f64) -> Value {
    json!({"folio": "3108290884", "fund": "PARAG PARIKH FLEXI CAP FUND - DIRECT PLAN",
           "tradingsymbol": isin, "average_price": 15.5, "last_price": last_price,
           "last_price_date": "", "pledged_quantity": 0, "pnl": 0, "quantity": quantity})
}

fn today() -> NaiveDate {
    Utc::now().date_naive()
}

fn last_close() -> NaiveDate {
    last_close_day(HoldingKind::Stock, today())
}

const CSV_HEADER: &str = "TradDt,BizDt,Sgmt,Src,FinInstrmTp,FinInstrmId,ISIN,TckrSymb,SctySrs,XpryDt,FininstrmActlXpryDt,StrkPric,OptnTp,FinInstrmNm,OpnPric,HghPric,LwPric,ClsPric,LastPric,PrvsClsgPric,UndrlygPric,SttlmPric,OpnIntrst,ChngInOpnIntrst,TtlTradgVol,TtlTrfVal,TtlNbOfTxsExctd,SsnId,NewBrdLotQty,Rmks,Rsvd1,Rsvd2,Rsvd3,Rsvd4\n";

fn csv_row(day: NaiveDate, isin: &str, ticker: &str, series: &str, close: &str) -> String {
    format!(
        "{day},{day},CM,NSE,STK,1,{isin},{ticker},{series},,,,,SOME NAME,1,1,1,{close},{close},1,,1,,,1,1,1,F1,1,,,,,\n"
    )
}

fn zipped(csv: &str) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file("prices.csv", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive.write_all(csv.as_bytes()).unwrap();
    archive.finish().unwrap().into_inner()
}

const AMFI_HEADER: &str = "Scheme Code;ISIN Div Payout/ ISIN Growth;ISIN Div Reinvestment;Scheme Name;Plan;Option;Net Asset Value;Date\r\n";

fn error(status: u16, kind: &str) -> Response {
    let body = json!({"status": "error", "message": "Some message.", "error_type": kind});
    (StatusCode::from_u16(status).unwrap(), body.to_string()).into_response()
}

async fn answer(
    State(fake): State<Arc<Fake>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut state = fake.state.lock().unwrap();
    state.asked.push(format!("{method} {}", uri.path()));
    let ok = |data: &Value| {
        json!({"status": "success", "data": data})
            .to_string()
            .into_response()
    };
    let compact = last_close().format("%Y%m%d").to_string();
    match uri.path() {
        "/session/token" => {
            assert_eq!(method, Method::POST);
            let form = String::from_utf8(body.to_vec()).unwrap();
            let key = AppKey {
                api_key: API_KEY.into(),
                api_secret: API_SECRET.into(),
            };
            let expected = format!(
                "api_key={API_KEY}&request_token={REQUEST_TOKEN}&checksum={}",
                checksum(&key, REQUEST_TOKEN)
            );
            if form != expected {
                return error(403, "TokenException");
            }
            state.sessions += 1;
            let token = format!("accesstoken425n{}", state.sessions);
            state.token = Some(token.clone());
            ok(
                &json!({"user_id": state.client, "user_name": "Kite Connect", "broker": "ZERODHA",
                       "api_key": API_KEY, "access_token": token, "refresh_token": ""}),
            )
        }
        path @ ("/portfolio/holdings" | "/mf/holdings") => {
            assert_eq!(method, Method::GET);
            assert_eq!(headers["x-kite-version"], "3");
            let wanted = state.token.as_ref().map(|t| format!("token {API_KEY}:{t}"));
            if wanted.as_deref() != headers["authorization"].to_str().ok() {
                return error(403, "TokenException");
            }
            if let Some((status, body)) = state.broken {
                return (StatusCode::from_u16(status).unwrap(), body).into_response();
            }
            ok(if path == "/mf/holdings" {
                &state.funds
            } else {
                &state.shares
            })
        }
        path if path.contains("BhavCopy_NSE") && path.contains(&compact) => {
            let mut csv = CSV_HEADER.to_string();
            if let Some(close) = state.share_close {
                csv += &csv_row(last_close(), SHARE, "SBIN", "EQ", close);
            }
            zipped(&csv).into_response()
        }
        // How the BSE says that there is no file.
        path if path.contains("BhavCopy_BSE") => "<!DOCTYPE html>".into_response(),
        "/spages/NAVAll.txt" => {
            let price = state.fund_close.unwrap_or("N.A.");
            let day = last_close().format("%d-%b-%Y");
            format!(
                "{AMFI_HEADER}\r\nOpen Ended Schemes(Equity Scheme)\r\n\r\nPPFAS Mutual Fund\r\n\
                 1;INF846K01WO1;-;Another Fund;Direct Plan;Growth Option;31.1766;{day}\r\n\
                 122639;{FUND};-;Parag Parikh Flexi Cap Fund;Direct Plan;Growth;{price};{day}\r\n"
            )
            .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

impl Fake {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Arc::new(Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: Mutex::new(FakeState {
                client: CLIENT,
                token: None,
                sessions: 0,
                shares: json!([share(SHARE, "SBIN", 10, 100.0)]),
                funds: json!([fund(FUND, 12.345, 19.9)]),
                broken: None,
                share_close: Some("101.00"),
                fund_close: Some("20.00"),
                asked: Vec::new(),
            }),
        });
        let app = Router::new().fallback(answer).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    fn set(&self, change: impl FnOnce(&mut FakeState)) {
        change(&mut self.state.lock().unwrap());
    }

    fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().asked)
    }

    fn kite(&self) -> Arc<Kite> {
        Arc::new(Kite::at(reqwest::Client::new(), &self.url))
    }

    fn sources(&self) -> Arc<PriceSources> {
        let client = reqwest::Client::new();
        Arc::new(vec![
            Arc::new(IndiaExchanges::at(client.clone(), &self.url, &self.url)) as _,
            Arc::new(Amfi::at(client, &self.url)) as _,
        ])
    }
}

struct Fixture {
    server: TestServer,
    user: TestUser,
    fake: Arc<Fake>,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let fake = Fake::start().await;
        let server = create_test_server_with_state(|state| {
            state.zerodha = fake.kite();
            state.price_sources = fake.sources();
        })
        .await;
        let user = new_user(&server, label).await;
        Self { server, user, fake }
    }

    async fn get(&self, path: &str) -> Value {
        let path = format!("/api/v1{path}");
        let response = get_authenticated(&self.server, &path, self.user.token()).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    async fn post(&self, path: &str, body: Value) -> TestResponse {
        let path = format!("/api/v1{path}");
        post_authenticated(&self.server, &path, self.user.token(), &body).await
    }

    async fn account_in(&self, name: &str, currency: &str) -> String {
        let body = json!({"name": name, "account_type": "INVESTMENT", "currency": currency});
        let response = self.post("/accounts", body).await;
        assert_status(&response, 201);
        str_of(&extract_json::<Value>(response), "id").to_string()
    }

    async fn account(&self, name: &str) -> String {
        self.account_in(name, "INR").await
    }

    async fn sign_in(&self, body: Value) -> TestResponse {
        self.post("/investment-providers/zerodha/sign-in", body)
            .await
    }

    /// Where the user is sent, when that is necessary.
    async fn login_url(&self, body: Value) -> Option<String> {
        let response = self.sign_in(body).await;
        assert_status(&response, 200);
        extract_json::<Value>(response)["login_url"]
            .as_str()
            .map(str::to_string)
    }

    /// The first sign-in for an account, up to Zerodha's page. Returns the state.
    async fn start(&self, account: &str, product: &str) -> String {
        let url = self
            .login_url(json!({"account_id": account, "product": product,
                              "api_key": API_KEY, "api_secret": API_SECRET}))
            .await
            .expect("a page to sign in at");
        state_in(&url)
    }

    /// The browser comes back from Zerodha. Returns where it is sent next.
    async fn come_back(&self, state: &str, extra: &str) -> String {
        let response = self
            .server
            .get(&format!(
                "/api/v1/investment-providers/zerodha/callback?action=login&state={state}&{extra}"
            ))
            .await;
        assert_eq!(response.status_code(), 303);
        response.header("location").to_str().unwrap().to_string()
    }

    async fn signed_in(&self, state: &str) -> String {
        self.come_back(
            state,
            &format!("status=success&request_token={REQUEST_TOKEN}"),
        )
        .await
    }

    async fn connect_kite(&self) -> String {
        let id = self.account("Shares").await;
        let state = self.start(&id, "KITE").await;
        assert_eq!(
            self.signed_in(&state).await,
            format!("/accounts/{id}?zerodha=connected")
        );
        id
    }

    /// Coin joins on the session Kite signed in with.
    async fn connect_both(&self) -> (String, String) {
        let kite = self.connect_kite().await;
        let coin = self.account("Funds").await;
        let url = self
            .login_url(json!({"account_id": coin, "product": "COIN"}))
            .await;
        assert_eq!(url, None, "today's session serves both");
        (kite, coin)
    }

    async fn holdings(&self, id: &str) -> Value {
        self.get(&format!("/accounts/{id}/holdings")).await
    }

    async fn total(&self, id: &str) -> String {
        str_of(&self.holdings(id).await, "total").to_string()
    }

    /// What the web app is told about the connection of an account.
    async fn connection(&self, id: &str) -> Value {
        let list = self.get("/investment-providers").await;
        let list = list.as_array().unwrap();
        list.iter()
            .find(|p| p["account_id"] == *id)
            .cloned()
            .unwrap_or(Value::Null)
    }

    async fn disconnect(&self, account: &str) {
        let connection = self.connection(account).await;
        let path = format!("/api/v1/investment-providers/{}", str_of(&connection, "id"));
        let response = delete_authenticated(&self.server, &path, self.user.token()).await;
        assert_status(&response, 204);
    }

    async fn sync(&self) -> PortfolioSyncReport {
        let pool = get_test_db_pool();
        let prices = PriceService::new(pool.clone(), self.fake.sources(), None);
        let zerodha = ZerodhaService::new(pool.clone(), self.fake.kite(), prices);
        let report =
            execute_portfolio_sync(&pool, &Default::default(), &zerodha, self.user.id(), None)
                .await
                .unwrap();
        serde_json::from_value(report).unwrap()
    }

    async fn refresh(&self, id: &str) -> Value {
        // A new source each time, as after the hour a file is kept.
        let pool = get_test_db_pool();
        let report = PriceService::new(pool, self.fake.sources(), None)
            .refresh(self.user.id(), Some(id.parse().unwrap()))
            .await
            .unwrap();
        serde_json::to_value(report).unwrap()
    }

    /// As if `days` had passed since everything was read.
    fn let_days_pass(&self, days: i64) {
        let mut conn = get_test_db_pool().get().unwrap();
        diesel::update(price_checks::table.filter(price_checks::user_id.eq(self.user.id())))
            .set(price_checks::checked_at.eq(Utc::now() - Duration::days(days)))
            .execute(&mut conn)
            .unwrap();
        let stored: Vec<NaiveDate> = market_prices::table
            .filter(market_prices::user_id.eq(self.user.id()))
            .order(market_prices::day)
            .select(market_prices::day)
            .distinct()
            .load(&mut conn)
            .unwrap();
        for day in stored {
            diesel::update(
                market_prices::table
                    .filter(market_prices::user_id.eq(self.user.id()))
                    .filter(market_prices::day.eq(day)),
            )
            .set(market_prices::day.eq(day - Duration::days(days)))
            .execute(&mut conn)
            .unwrap();
        }
        diesel::update(zerodha_connections::table.find(self.user.id()))
            .set(zerodha_connections::session_ends_at.eq(Utc::now() - Duration::hours(1)))
            .execute(&mut conn)
            .unwrap();
    }

    fn has_connection(&self) -> bool {
        let mut conn = get_test_db_pool().get().unwrap();
        diesel::select(diesel::dsl::exists(
            zerodha_connections::table.find(self.user.id()),
        ))
        .get_result(&mut conn)
        .unwrap()
    }

    async fn transactions(&self) -> usize {
        self.get("/transactions?limit=100")
            .await
            .as_array()
            .unwrap()
            .len()
    }
}

fn state_in(url: &str) -> String {
    let url = reqwest::Url::parse(url).unwrap();
    let (_, params) = url
        .query_pairs()
        .find(|(name, _)| name == "redirect_params")
        .unwrap();
    params.strip_prefix("state=").unwrap().to_string()
}

fn error_of(response: TestResponse) -> String {
    str_of(&extract_json::<Value>(response), "error").to_string()
}

// ------------------------------------------------------------ reading answers

#[test]
fn test_the_checksum_is_the_sha256_of_key_token_and_secret() {
    let key = AppKey {
        api_key: "abc".into(),
        api_secret: "".into(),
    };
    // The published SHA-256 of "abc".
    assert_eq!(
        checksum(&key, ""),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let key = AppKey {
        api_key: "a".into(),
        api_secret: "c".into(),
    };
    assert_eq!(checksum(&key, "b"), checksum(&key, "b"));
    assert_eq!(
        checksum(&key, "b"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn test_a_session_ends_at_the_next_six_in_the_morning_in_india() {
    let at = |text: &str| text.parse::<DateTime<Utc>>().unwrap();
    // 05:59 and 06:00 in India.
    for (now, ends) in [
        ("2026-12-31T00:29:00Z", "2026-12-31T00:30:00Z"),
        ("2026-12-31T00:30:00Z", "2027-01-01T00:30:00Z"),
        ("2026-12-31T20:00:00Z", "2027-01-01T00:30:00Z"),
    ] {
        assert_eq!(session_end(at(now)), at(ends), "{now}");
    }
}

#[test]
fn test_the_login_address_carries_the_state() {
    let url = login_url("my key", "abc-_123");
    assert_eq!(
        url,
        "https://kite.zerodha.com/connect/login?v=3&api_key=my%20key&redirect_params=state%3Dabc-_123"
    );
    assert_eq!(state_in(&url), "abc-_123");
}

#[test]
fn test_recently_bought_and_pledged_shares_are_counted_once() {
    let mut bought = share(SHARE, "SBIN", 16, 762.45);
    bought["t1_quantity"] = json!(4);
    bought["collateral_quantity"] = json!(5);
    let mut pledged = share(OTHER_SHARE, "AARON", 0, 352.95);
    pledged["collateral_quantity"] = json!(7);
    pledged["exchange"] = json!("BSE");
    // Bought with a loan: not the user's own.
    pledged["mtf"] = json!({"quantity": 1000, "average_price": 100, "value": 100000});
    let sold = share("INE117A01022", "ABB", 0, 7470.0);
    let etf = share("INF204KB17I5", "GOLDBEES", 3, 101.05);
    let body = json!({"status": "success", "data": [bought, pledged, sold, etf]}).to_string();

    let held = read_shares(&body).unwrap();
    let units: Vec<_> = held
        .iter()
        .map(|h| {
            let i = &h.instrument;
            format!(
                "{} {} {} {} {}",
                i.name,
                i.symbol,
                i.exchange,
                i.kind.as_str(),
                h.units
            )
        })
        .collect();
    assert_eq!(
        units,
        [
            "SBIN INE062A01020 NSE STOCK 25",
            "AARON INE721Z01010 BSE STOCK 7",
            "GOLDBEES INF204KB17I5 NSE FUND 3",
        ]
    );
    assert_eq!(held[0].average_price, Some(dec_str("80.5")));
    assert_eq!(held[0].last_price, Some(dec_str("762.45")));
    assert_eq!(held[0].instrument.currency, CurrencyCode::Inr);
}

#[test]
fn test_a_fund_in_two_folios_and_its_pledged_units_are_added_up() {
    let mut first = fund(FUND, 382.488, 84.86);
    first["last_price_date"] = json!("2026-12-30");
    first["average_price"] = json!(10.0);
    let mut second = fund(FUND, 17.512, 84.86);
    second["pledged_quantity"] = json!(100.0);
    second["average_price"] = json!(20.0);
    let other = fund("INF666M01451", 1.334, 0.0);
    let body = json!({"status": "success", "data": [first, second, other]}).to_string();

    let held = read_funds(&body).unwrap();
    assert_eq!(held.len(), 2);
    assert_eq!(held[0].units, dec_str("500"));
    assert_eq!(held[0].instrument.exchange, "AMFI");
    assert_eq!(held[0].instrument.kind, HoldingKind::Fund);
    // (382.488 x 10 + 117.512 x 20) / 500
    assert_eq!(held[0].average_price, Some(dec_str("12.35024")));
    assert_eq!(
        held[0].last_price_day,
        NaiveDate::from_ymd_opt(2026, 12, 30)
    );
    assert_eq!(held[1].units, dec_str("1.334"));
    assert_eq!(held[1].last_price, None, "0 is no price");
    assert_eq!(held[1].last_price_day, None);
}

#[test]
fn test_an_answer_that_is_no_list_of_holdings_is_refused() {
    for body in [
        "<html>",
        "{}",
        r#"{"data": null}"#,
        r#"{"data": [{"tradingsymbol": "SBIN"}]}"#,
        r#"{"data": [{"tradingsymbol": "", "quantity": 1}]}"#,
    ] {
        assert_eq!(read_shares(body), Err(KiteError::Unreadable), "{body}");
        assert_eq!(read_funds(body), Err(KiteError::Unreadable), "{body}");
    }
    assert_eq!(read_shares(r#"{"data": []}"#), Ok(Vec::new()));
}

#[test]
fn test_the_amfi_file_is_read_by_isin() {
    let file = "Scheme Code;ISIN Div Payout/ ISIN Growth;ISIN Div Reinvestment;Scheme Name;Plan;Option;Net Asset Value;Date\r\n\
        \r\nOpen Ended Schemes(Children\u{92}s Fund - Childrens' Fund)\r\n\r\nAxis Mutual Fund\r\n\r\n\
        135762;INF846K01WO1;-;Axis Children's Fund;Direct Plan;Growth Option;31.1766;30-Dec-2026\r\n\
        106186;INF789F01FE9;INF789F01FF6;UTI Annual Interval Fund - I;Regular Plan;IDCW;11.1361;30-Dec-2026\r\n\
        100001;INF000A01AA1;-;Old Fund;Regular Plan;IDCW;N.A.;02-Jul-2018\r\n\
        100002;INF000A01AB9;-;Closed Fund;Regular Plan;IDCW;0.0000;02-Jul-2018\r\n";
    let prices = FundPrices::read(file).unwrap();
    let growth = prices.get("INF846K01WO1").unwrap();
    assert_eq!(growth.price, dec_str("31.1766"));
    assert_eq!(Some(growth.day), NaiveDate::from_ymd_opt(2026, 12, 30));
    // Both ISINs of a fund have its price.
    assert_eq!(prices.get("INF789F01FE9"), prices.get("INF789F01FF6"));
    assert!(prices.get("INF789F01FE9").is_some());
    for missing in ["INF000A01AA1", "INF000A01AB9", "-", "INE062A01020"] {
        assert_eq!(prices.get(missing), None, "{missing}");
    }
    for broken in ["", "<html>", AMFI_HEADER] {
        assert_eq!(
            FundPrices::read(broken).err(),
            Some(PriceSourceError::Unreadable)
        );
    }
}

#[test]
fn test_the_price_files_of_the_exchanges_are_read() {
    let day = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
    let csv = [
        CSV_HEADER,
        &csv_row(day, "INE101A01026", "M&M", "EQ", "3402.90"),
        &csv_row(day, "INE101A01026", "M&M", "IV", "1.00"),
        &csv_row(day, "IN0020200161", "SGBAUG28V", "GB", "12310.33"),
        &csv_row(day, "INE000A01010", "NEVER", "EQ", ""),
    ]
    .concat();
    let from_nse = DayPrices::read_zipped(&zipped(&csv)).unwrap().unwrap();
    let from_bse = DayPrices::read(csv.as_bytes()).unwrap().unwrap();
    for prices in [from_nse, from_bse] {
        assert_eq!(
            prices.get("INE101A01026").unwrap().price,
            dec_str("3402.90"),
            "the main series counts"
        );
        assert_eq!(prices.get("M&M"), prices.get("INE101A01026"));
        assert_eq!(prices.get("IN0020200161").unwrap().day, day);
        assert_eq!(prices.get("INE000A01010"), None);
    }
    // A web page instead of a file means that there is none.
    assert!(DayPrices::read(b"<!DOCTYPE html>").unwrap().is_none());
    assert!(DayPrices::read_zipped(b"<html>").unwrap().is_none());
    assert_eq!(
        DayPrices::read_zipped(b"PK but not a zip").err(),
        Some(PriceSourceError::Unreadable)
    );
}

#[tokio::test]
async fn test_a_price_file_is_fetched_once_for_every_symbol() {
    let fake = Fake::start().await;
    let source = IndiaExchanges::at(reqwest::Client::new(), &fake.url, &fake.url);
    let instrument = |symbol: &str| Instrument {
        symbol: symbol.to_string(),
        exchange: "NSE".to_string(),
        name: symbol.to_string(),
        kind: HoldingKind::Stock,
        currency: CurrencyCode::Inr,
        quoted_in_pence: false,
    };
    let year_ago = today() - Duration::days(365);
    for symbol in [SHARE, "SBIN"] {
        let closes = source
            .daily_closes("", &instrument(symbol), year_ago)
            .await
            .unwrap();
        assert_eq!(closes.len(), 1, "only the latest");
        assert_eq!(closes[0].price, dec_str("101"));
        assert_eq!(closes[0].day, last_close());
    }
    assert_eq!(fake.take_asked().len(), 1);

    // Nobody has it: the BSE is asked too, and holidays are not asked for again.
    let unknown = instrument("INE000A01010");
    let closes = source.daily_closes("", &unknown, year_ago).await.unwrap();
    assert_eq!(closes, []);
    let first = fake.take_asked().len();
    assert!(first > 1);
    source.daily_closes("", &unknown, year_ago).await.unwrap();
    assert_eq!(fake.take_asked().len(), 0);

    let nobody = IndiaExchanges::at(
        reqwest::Client::new(),
        "http://127.0.0.1:1",
        "http://127.0.0.1:1",
    );
    let answer = nobody.daily_closes("", &unknown, year_ago).await;
    assert_eq!(answer, Err(PriceSourceError::Unavailable));
}

#[test]
fn test_an_isin_is_told_from_a_ticker() {
    for isin in ["INE062A01020", "INF879O01027", "US0231351067"] {
        assert!(is_isin(isin), "{isin}");
    }
    for ticker in [
        "AMZN",
        "BTC-USD",
        "ine062a01020",
        "HDFCSILVERETF",
        "SBINIFTYETFX",
    ] {
        assert!(!is_isin(ticker), "{ticker}");
    }
}

// ------------------------------------------------------------------ connecting

#[tokio::test]
async fn test_kite_and_coin_connect_with_one_sign_in_and_show_their_own_value() {
    let f = Fixture::new("zboth").await;
    let (kite, coin) = f.connect_both().await;
    assert_eq!(
        f.fake.state.lock().unwrap().sessions,
        1,
        "a second sign-in would end the first session"
    );

    let view = f.holdings(&kite).await;
    assert_eq!(str_of(&view, "total"), "1000.00", "10 shares at 100.00");
    assert_eq!(str_of(&view, "synced_from"), "ZERODHA");
    let holding = &view["holdings"][0];
    assert_eq!(view["holdings"].as_array().unwrap().len(), 1);
    assert_eq!(str_of(holding, "symbol"), SHARE);
    assert_eq!(str_of(holding, "name"), "SBIN");
    assert_eq!(str_of(holding, "average_price"), "80.5");
    assert_eq!(str_of(holding, "price_source"), "ZERODHA");
    assert_eq!(holding["price_day"], json!(today().to_string()));

    let view = f.holdings(&coin).await;
    assert_eq!(str_of(&view, "total"), "246.90", "12.345 units at 20.00");
    let holding = &view["holdings"][0];
    // The official price of the day, not the 19.90 Zerodha still had.
    assert_eq!(str_of(holding, "price_source"), "AMFI");
    assert_eq!(str_of(holding, "price"), "20");

    let account = f.get(&format!("/accounts/{kite}")).await;
    assert_eq!(account["balance"], json!(1000.0));
    assert_eq!(account["price_old"], false);
    assert_eq!(f.transactions().await, 0, "nothing is booked");

    let connection = f.connection(&coin).await;
    assert_eq!(connection["provider_type"], "ZERODHA");
    assert_eq!(connection["zerodha"]["product"], "COIN");
    assert_eq!(connection["zerodha"]["signed_in"], true);
    assert_eq!(connection["zerodha"]["read_problem"], Value::Null);
    assert!(connection["zerodha"]["units_read_at"].is_string());
}

#[tokio::test]
async fn test_net_worth_converts_rupees() {
    let f = Fixture::new("znet").await;
    let id = f.connect_kite().await;
    let summary = f.get("/accounts/summary").await;
    let account = &summary["accounts"][0];
    assert_eq!(str_of(account, "id"), id);
    let rate = dec(account, "rate");
    assert!(rate > dec_str("0") && rate < dec_str("1"), "{rate}");
    let expected = (dec_str("1000") * rate).with_scale_round(2, bigdecimal::RoundingMode::HalfUp);
    let net = dec(&summary, "net");
    assert!(
        (&net - &expected).abs() <= dec_str("0.01"),
        "{net} {expected}"
    );
    let worth = f.get("/analytics/net-worth").await;
    assert!((dec(&worth, "total") - net).abs() <= dec_str("0.01"));
}

#[tokio::test]
async fn test_a_second_account_for_the_same_product_is_refused() {
    let f = Fixture::new("zdup").await;
    let first = f.account("Shares").await;
    let second = f.account("More shares").await;
    // Both sign-ins were started before either finished.
    let state = f.start(&first, "KITE").await;
    let late = f.start(&second, "KITE").await;
    assert!(f.signed_in(&state).await.ends_with("connected"));
    assert_eq!(
        f.signed_in(&late).await,
        format!("/accounts/{second}?zerodha=duplicate")
    );
    assert_eq!(f.connection(&second).await, Value::Null);

    let refused = f
        .sign_in(json!({"account_id": second, "product": "KITE"}))
        .await;
    assert_status(&refused, 409);
    assert!(error_of(refused).contains("\"Shares\" already follows your Kite holdings"));
    // Coin is another account at Zerodha.
    assert_eq!(
        f.login_url(json!({"account_id": second, "product": "COIN"}))
            .await,
        None
    );
}

/// The reference the check of #390 compares names the product, and is per user.
#[tokio::test]
async fn test_the_stored_reference_tells_kite_from_coin() {
    let f = Fixture::new("zref").await;
    f.connect_both().await;
    let mut conn = get_test_db_pool().get().unwrap();
    let mut refs: Vec<Option<String>> = investment_providers::table
        .filter(investment_providers::user_id.eq(f.user.id()))
        .select(investment_providers::external_account_ref)
        .load(&mut conn)
        .unwrap();
    refs.sort();
    assert_eq!(
        refs,
        [
            Some(format!("COIN:{CLIENT}")),
            Some(format!("KITE:{CLIENT}"))
        ]
    );
}

#[tokio::test]
async fn test_a_changed_expired_or_foreign_state_is_refused() {
    let f = Fixture::new("zstate").await;
    let id = f.account("Shares").await;
    let good = f.start(&id, "KITE").await;
    f.fake.take_asked();

    let account_id: Uuid = id.parse().unwrap();
    let old = ZerodhaState {
        user_id: f.user.id(),
        account_id,
        product: ZerodhaProduct::Kite,
        new_key: true,
    };
    let old = create_zerodha_state(old, Utc::now() - Duration::minutes(16)).unwrap();
    let mut changed = good.clone().into_bytes();
    changed[30] = if changed[30] == b'A' { b'B' } else { b'A' };
    let changed = String::from_utf8(changed).unwrap();
    // Made for a bank, by the same server.
    let bank = create_bank_oauth_state(f.user.id(), account_id).unwrap();
    for state in ["", "abc", &changed, &old, &bank] {
        assert_eq!(f.signed_in(state).await, "/accounts?zerodha=expired");
    }
    assert_eq!(f.fake.take_asked(), Vec::<String>::new());
    assert_eq!(f.connection(&id).await, Value::Null);

    // The untouched one still works.
    assert!(f.signed_in(&good).await.ends_with("connected"));
}

#[tokio::test]
async fn test_a_sign_in_that_did_not_work_connects_nothing() {
    let f = Fixture::new("zfail").await;
    let id = f.account("Shares").await;
    let state = f.start(&id, "KITE").await;
    let page = |outcome: &str| format!("/accounts/{id}?zerodha={outcome}");

    assert_eq!(f.come_back(&state, "status=error").await, page("cancelled"));
    assert_eq!(
        f.come_back(&state, "status=success").await,
        page("cancelled")
    );
    assert_eq!(
        f.come_back(&state, "status=success&request_token=used")
            .await,
        page("key_refused")
    );
    f.fake.set(|s| s.broken = Some((503, "down")));
    assert_eq!(f.signed_in(&state).await, page("not_read"));
    assert_eq!(f.connection(&id).await, Value::Null);
    assert_eq!(f.holdings(&id).await["method"], "LEDGER");

    // The sign-in itself worked, so trying again needs no other one.
    f.fake.set(|s| s.broken = None);
    let again = f
        .login_url(json!({"account_id": id, "product": "KITE"}))
        .await;
    assert_eq!(again, None);
    assert_eq!(f.total(&id).await, "1000.00");
}

#[tokio::test]
async fn test_what_cannot_be_connected_is_refused_before_the_sign_in() {
    let f = Fixture::new("zrefuse").await;
    let euros = f.account_in("Euros", "EUR").await;
    let rupees = f.account("Rupees").await;
    let key = json!({"api_key": API_KEY, "api_secret": API_SECRET});
    let with = |more: Value| {
        let mut body = key.clone();
        body.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        body
    };
    for (body, status, reason) in [
        (
            with(json!({"account_id": euros, "product": "KITE"})),
            422,
            "must be in INR",
        ),
        (with(json!({"account_id": rupees})), 422, "Kite or Coin"),
        (
            json!({"account_id": rupees, "product": "KITE"}),
            422,
            "Enter the API key",
        ),
        (
            json!({"account_id": rupees, "product": "KITE", "api_key": API_KEY}),
            422,
            "both",
        ),
        (
            with(json!({"account_id": Uuid::new_v4(), "product": "KITE"})),
            404,
            "not found",
        ),
    ] {
        let refused = f.sign_in(body).await;
        assert_status(&refused, status);
        let error = error_of(refused);
        assert!(error.contains(reason), "{error}");
    }
    // Somebody else's account.
    let other = new_user(&f.server, "zother").await;
    let refused = post_authenticated(
        &f.server,
        "/api/v1/investment-providers/zerodha/sign-in",
        other.token(),
        &with(json!({"account_id": rupees, "product": "KITE"})),
    )
    .await;
    assert_status(&refused, 404);

    // The form for permanent keys is not the way in.
    let refused = f
        .post(
            "/investment-providers",
            with(json!({"account_id": rupees, "provider_type": "ZERODHA"})),
        )
        .await;
    assert_status(&refused, 422);
    assert_eq!(f.fake.take_asked(), Vec::<String>::new());
}

/// Every write of the web app is rehearsed first (#114). That must not reach Zerodha.
#[tokio::test]
async fn test_the_rehearsal_of_a_sign_in_does_not_ask_zerodha() {
    let f = Fixture::new("zask").await;
    f.connect_kite().await;
    let coin = f.account("Funds").await;
    f.fake.take_asked();
    let response = f
        .server
        .post("/api/v1/investment-providers/zerodha/sign-in")
        .add_header("Authorization", format!("Bearer {}", f.user.token()))
        .add_header("X-External-Writes", "ask")
        .json(&json!({"account_id": coin, "product": "COIN"}))
        .await;
    assert_status(&response, 200);
    assert_eq!(f.total(&coin).await, "246.90");
    let asked = f.fake.take_asked();
    let reads = |path: &str| asked.iter().filter(|a| a.contains(path)).count();
    // Once to see that it can be read, once with the other account.
    assert_eq!(reads("/mf/holdings"), 2, "{asked:?}");
    assert_eq!(reads("/portfolio/holdings"), 1, "{asked:?}");
}

// ------------------------------------------------------------- between sign-ins

#[tokio::test]
async fn test_the_next_day_both_values_follow_the_prices_without_a_sign_in() {
    let f = Fixture::new("znext").await;
    let (kite, coin) = f.connect_both().await;
    f.let_days_pass(5);
    f.fake.set(|s| {
        s.token = None;
        s.share_close = Some("110.00");
        s.fund_close = Some("21.00");
    });
    f.fake.take_asked();

    assert_eq!(f.refresh(&kite).await["summary"]["updated"], 1);
    assert_eq!(f.refresh(&coin).await["summary"]["updated"], 1);
    assert_eq!(f.total(&kite).await, "1100.00");
    assert_eq!(f.total(&coin).await, "259.25", "12.345 x 21.00");
    let holding = f.holdings(&kite).await["holdings"][0].clone();
    assert_eq!(str_of(&holding, "price_source"), "INDIA_EXCHANGES");
    assert_eq!(holding["price_old"], false);
    let asked = f.fake.take_asked();
    assert!(!asked.iter().any(|a| a.contains("holdings")), "{asked:?}");
    assert_eq!(f.transactions().await, 0);
}

#[tokio::test]
async fn test_a_missing_price_keeps_the_last_value_and_marks_it_old() {
    let f = Fixture::new("zmissing").await;
    let (kite, coin) = f.connect_both().await;
    f.let_days_pass(9);
    f.fake.set(|s| {
        s.share_close = None;
        s.fund_close = None;
    });
    f.refresh(&kite).await;
    f.refresh(&coin).await;
    for (id, total) in [(&kite, "1000.00"), (&coin, "246.90")] {
        assert_eq!(f.total(id).await, total);
        assert_eq!(f.holdings(id).await["holdings"][0]["price_old"], true);
        assert_eq!(f.get(&format!("/accounts/{id}")).await["price_old"], true);
    }
}

#[tokio::test]
async fn test_an_ended_session_is_no_failed_sync() {
    let f = Fixture::new("zended").await;
    let (kite, coin) = f.connect_both().await;
    let read_at = f.connection(&kite).await["zerodha"]["units_read_at"].clone();
    // Signed out at Zerodha, before the session's time was up.
    f.fake.set(|s| s.token = None);

    for round in ["refused by Zerodha", "known to be over"] {
        let report = f.sync().await;
        assert_eq!(
            (report.total_synced, report.total_failed),
            (0, 0),
            "{round}"
        );
        assert_eq!(report.synced_accounts.len(), 2);
        for account in &report.synced_accounts {
            assert_eq!(account.status, "sign_in_needed");
            assert_eq!(account.error, None);
            assert_eq!(account.previous_balance, account.new_value);
        }
        assert_eq!(f.total(&kite).await, "1000.00");
        assert_eq!(f.total(&coin).await, "246.90");
    }
    let connection = f.connection(&kite).await;
    assert_eq!(connection["zerodha"]["signed_in"], false);
    assert_eq!(connection["zerodha"]["units_read_at"], read_at);
    assert_eq!(connection["zerodha"]["read_problem"], Value::Null);

    // The stored key is enough to sign in again.
    let url = f.login_url(json!({"account_id": kite})).await.unwrap();
    assert!(url.contains(API_KEY));
    assert!(f.signed_in(&state_in(&url)).await.ends_with("connected"));
    assert_eq!(f.connection(&coin).await["zerodha"]["signed_in"], true);
}

#[tokio::test]
async fn test_signing_in_after_a_purchase_updates_the_units_of_both() {
    let f = Fixture::new("zbuy").await;
    let (kite, coin) = f.connect_both().await;
    // Money on its way to Zerodha counts until the units it bought are read.
    let moved = f
        .post(
            "/transactions",
            json!({"account_id": kite, "title": "To Zerodha", "amount": 500.0,
                   "date": Utc::now().to_rfc3339()}),
        )
        .await;
    assert_status(&moved, 201);
    assert_eq!(f.total(&kite).await, "1500.00");

    f.let_days_pass(1);
    f.fake.set(|s| {
        s.shares = json!([
            share(SHARE, "SBIN-BE", 15, 100.0),
            share(OTHER_SHARE, "AARON", 2, 50.0)
        ]);
        s.funds = json!([fund(FUND, 20.0, 19.9)]);
    });
    let url = f.login_url(json!({"account_id": coin})).await.unwrap();
    assert_eq!(
        f.signed_in(&state_in(&url)).await,
        format!("/accounts/{coin}?zerodha=connected")
    );
    let view = f.holdings(&kite).await;
    assert_eq!(str_of(&view, "total"), "1600.00");
    assert_eq!(str_of(&view, "cash"), "0.00");
    assert_eq!(view["holdings"].as_array().unwrap().len(), 2);
    assert_eq!(f.total(&coin).await, "400.00");

    // Everything of one share was sold.
    f.fake
        .set(|s| s.shares = json!([share(SHARE, "SBIN-BE", 15, 100.0)]));
    assert_eq!(f.login_url(json!({"account_id": kite})).await, None);
    let view = f.holdings(&kite).await;
    assert_eq!(str_of(&view, "total"), "1500.00");
    assert_eq!(view["holdings"].as_array().unwrap().len(), 1);

    // Reading the same units again changes nothing.
    let changes = view["changes"].as_array().unwrap().len();
    let report = f.sync().await;
    assert_eq!((report.total_synced, report.total_failed), (2, 0));
    assert_eq!(report.synced_accounts[0].status, "no_change");
    let view = f.holdings(&kite).await;
    assert_eq!(view["changes"].as_array().unwrap().len(), changes);
}

#[tokio::test]
async fn test_an_unreadable_answer_leaves_the_units_alone() {
    let f = Fixture::new("zbroken").await;
    let (kite, _) = f.connect_both().await;
    for (status, body, reason) in [
        (
            200,
            r#"{"status":"success","data":null}"#,
            "could not be read",
        ),
        (
            429,
            r#"{"error_type":"NetworkException"}"#,
            "too many requests",
        ),
        (502, "<html>", "didn't answer"),
    ] {
        f.fake.set(|s| s.broken = Some((status, body)));
        let report = f.sync().await;
        assert_eq!((report.total_synced, report.total_failed), (0, 2));
        let error = report.synced_accounts[0].error.clone().unwrap();
        assert!(error.contains(reason), "{error}");
        assert_eq!(f.total(&kite).await, "1000.00");
        let connection = f.connection(&kite).await;
        assert_eq!(connection["zerodha"]["read_problem"], json!(error));
        assert_eq!(connection["zerodha"]["signed_in"], true);
    }
    // Gone after the next good read.
    f.fake.set(|s| s.broken = None);
    f.sync().await;
    let connection = f.connection(&kite).await;
    assert_eq!(connection["zerodha"]["read_problem"], Value::Null);
}

#[tokio::test]
async fn test_without_any_market_price_the_average_cost_stands_in() {
    let f = Fixture::new("zcost").await;
    let mut unpriced = share(OTHER_SHARE, "AARON", 2, 0.0);
    unpriced["average_price"] = json!(161.0);
    let mut unknown = share("INE117A01022", "ABB", 3, 0.0);
    unknown["average_price"] = json!(0);
    f.fake
        .set(|s| s.shares = json!([share(SHARE, "SBIN", 10, 0.0), unpriced, unknown]));
    let id = f.connect_kite().await;

    let view = f.holdings(&id).await;
    // The free plan may leave the last price out: then the exchange's close counts.
    assert_eq!(
        str_of(&view["holdings"][0], "price_source"),
        "INDIA_EXCHANGES"
    );
    assert_eq!(str_of(&view["holdings"][0], "value"), "1010.00");
    let holding = &view["holdings"][1];
    assert_eq!(str_of(holding, "price_source"), "COST");
    assert_eq!(
        str_of(holding, "price_error"),
        "NSE and BSE gave no price for this symbol."
    );
    assert_eq!(str_of(&view["changes"][0], "name"), "AARON");
    assert_eq!(str_of(holding, "value"), "322.00");
    assert_eq!(holding["price_old"], true);
    assert_eq!(view["holdings"].as_array().unwrap().len(), 2);
    let problem = f.connection(&id).await["zerodha"]["read_problem"].clone();
    assert!(problem.as_str().unwrap().contains("no price for ABB"));

    // A price that turns up replaces it.
    f.fake.set(|s| {
        s.shares = json!([share(OTHER_SHARE, "AARON", 2, 352.95)]);
    });
    assert_eq!(f.login_url(json!({"account_id": id})).await, None);
    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view, "total"), "705.90");
    assert_eq!(view["holdings"][0]["price_old"], false);
}

// ----------------------------------------------------------- after connecting

#[tokio::test]
async fn test_units_from_zerodha_cannot_be_changed_by_hand_until_disconnected() {
    let f = Fixture::new("zhand").await;
    let (kite, coin) = f.connect_both().await;
    let holding = str_of(&f.holdings(&kite).await["holdings"][0], "id").to_string();
    let sell = json!({"kind": "SELL", "holding_id": holding, "units": "1",
                      "day": today().to_string()});
    let path = format!("/accounts/{kite}/holding-changes");
    let refused = f.post(&path, sell.clone()).await;
    assert_status(&refused, 422);
    assert!(error_of(refused).contains("come from Zerodha"));
    let stop = put_authenticated(
        &f.server,
        &format!("/api/v1/accounts/{kite}/value-method"),
        f.user.token(),
        &json!({"method": "LEDGER"}),
    )
    .await;
    assert_status(&stop, 422);

    f.disconnect(&kite).await;
    assert_eq!(f.total(&kite).await, "1000.00", "the units stay");
    assert_eq!(f.holdings(&kite).await["synced_from"], Value::Null);
    assert_status(&f.post(&path, sell).await, 201);
    assert_eq!(f.total(&kite).await, "900.00");
    assert!(f.has_connection(), "Coin still uses the key");

    // Connected again, what Zerodha says counts.
    let again = f
        .login_url(json!({"account_id": kite, "product": "KITE"}))
        .await;
    assert_eq!(again, None);
    assert_eq!(f.total(&kite).await, "1000.00");

    for id in [&kite, &coin] {
        f.disconnect(id).await;
    }
    assert!(!f.has_connection(), "the key goes with the last account");
}

#[tokio::test]
async fn test_deleting_the_last_account_forgets_the_key() {
    let f = Fixture::new("zdelete").await;
    let id = f.connect_kite().await;
    assert!(f.has_connection());
    let path = format!("/api/v1/accounts/{id}");
    let deleted = delete_authenticated(&f.server, &path, f.user.token()).await;
    assert_status(&deleted, 204);
    assert!(!f.has_connection());
}

#[tokio::test]
async fn test_signing_in_as_somebody_else_changes_nothing() {
    let f = Fixture::new("zclient").await;
    let (kite, _) = f.connect_both().await;
    f.let_days_pass(1);
    f.fake.set(|s| {
        s.client = "AB0001";
        s.shares = json!([share(SHARE, "SBIN", 99, 100.0)]);
    });
    let url = f.login_url(json!({"account_id": kite})).await.unwrap();
    assert_eq!(
        f.signed_in(&state_in(&url)).await,
        format!("/accounts/{kite}?zerodha=other_client")
    );
    assert_eq!(f.total(&kite).await, "1000.00");
    assert_eq!(f.connection(&kite).await["zerodha"]["signed_in"], false);
}

/// A mistyped new key must not cost the user the one that works.
#[tokio::test]
async fn test_a_refused_new_key_leaves_the_old_one_in_use() {
    let f = Fixture::new("znewkey").await;
    let kite = f.connect_kite().await;
    let url = f
        .login_url(json!({"account_id": kite, "api_key": "mistyped", "api_secret": "x"}))
        .await
        .unwrap();
    assert!(url.contains("mistyped"));
    assert!(f.signed_in(&state_in(&url)).await.ends_with("key_refused"));
    assert_eq!(f.login_url(json!({"account_id": kite})).await, None);
}

// --------------------------------------------------------------------- secrets

#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn test_no_secret_is_logged_returned_or_stored_in_the_clear() {
    let f = Fixture::new("zsecret").await;
    let log = CapturedLog::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (kite, _) = f.connect_both().await;
    f.fake.set(|s| s.broken = Some((500, "down")));
    f.sync().await;
    f.fake.set(|s| s.token = None);
    f.sync().await;
    let url = f.login_url(json!({"account_id": kite})).await.unwrap();
    f.come_back(&state_in(&url), "status=success&request_token=used")
        .await;
    let returned = f.get("/investment-providers").await.to_string();
    drop(_guard);

    let secrets = [API_SECRET, REQUEST_TOKEN, "accesstoken425", CLIENT];
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("Zerodha answered 500"), "{logged}");
    let mut conn = get_test_db_pool().get().unwrap();
    let (app_key, session): (Option<String>, Option<String>) = zerodha_connections::table
        .find(f.user.id())
        .select((zerodha_connections::app_key, zerodha_connections::session))
        .first(&mut conn)
        .unwrap();
    let stored = format!("{app_key:?} {session:?}");
    for secret in secrets.iter().chain([&API_KEY]) {
        assert!(!logged.contains(secret), "{secret} was logged");
        assert!(!returned.contains(secret), "{secret} was returned");
        assert!(!stored.contains(secret), "{secret} is readable");
    }

    // The request log of the server keeps the token of a callback out too.
    let callback = "/api/v1/investment-providers/zerodha/callback";
    let uri: Uri = format!("{callback}?request_token=abc&state=def")
        .parse()
        .unwrap();
    assert_eq!(loggable(&uri), callback);
    let uri: Uri = "/api/v1/transactions?limit=5".parse().unwrap();
    assert_eq!(loggable(&uri), "/api/v1/transactions?limit=5");
}
