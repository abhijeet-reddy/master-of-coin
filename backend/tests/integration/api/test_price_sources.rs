//! Reading what EODHD and Alpha Vantage answer (#418). The bodies were recorded on
//! 31 Dec 2026 with the public demo keys and cut to a few rows. The search answer follows
//! EODHD's documentation: its demo key refuses searches.

use std::sync::{Arc, Mutex};

use super::v2_helpers::dec_str;
use axum::{Router, extract::State, http::StatusCode, routing::get};
use chrono::NaiveDate;
use master_of_coin_backend::{
    models::holding::Instrument,
    services::price_source::{AlphaVantage, Eodhd, PriceSource, PriceSourceError},
    types::{CurrencyCode, HoldingKind},
};

const AMZN: &str = r#"[
{"date":"2026-12-29","open":273.29,"high":274.63,"low":272.37,"close":273.99,"adjusted_close":273.99,"volume":19821004},
{"date":"2026-12-30","open":274.1,"high":275.2,"low":271.8,"close":272.05,"adjusted_close":272.05,"volume":20110233}]"#;

const SEARCH: &str = r#"[
{"Code":"AMZ","Exchange":"XETRA","Name":"Amazon.com Inc","Type":"Common Stock","Country":"Germany","Currency":"EUR","ISIN":"US0231351067","previousClose":232.1,"previousCloseDate":"2026-12-30"},
{"Code":"AMZN","Exchange":"US","Name":"Amazon.com Inc","Type":"Common Stock","Country":"USA","Currency":"USD","ISIN":"US0231351067","previousClose":272.05,"previousCloseDate":"2026-12-30"},
{"Code":"AMZN34","Exchange":"SA","Name":"Amazon.com Inc","Type":"Common Stock","Country":"Brazil","Currency":"BRL","ISIN":"BRAMZNBDR002","previousClose":60.1,"previousCloseDate":"2026-12-30"},
{"Code":"AMZI","Exchange":"LSE","Name":"Amazon Income ETP","Type":"ETF","Country":"UK","Currency":"GBX","ISIN":null,"previousClose":801.5,"previousCloseDate":"2026-12-30"},
{"Code":"AMZN-USD","Exchange":"CC","Name":"Tokenized Amazon","Type":"Crypto","Country":"Unknown","Currency":"USD","ISIN":null,"previousClose":1.2,"previousCloseDate":"2026-12-31"},
{"Code":"AMZNX","Exchange":"INDX","Name":"Some index","Type":"INDEX","Country":"USA","Currency":"USD","ISIN":null,"previousClose":1.0,"previousCloseDate":"2026-12-30"}]"#;

const IBM: &str = r#"{"Meta Data":{"1. Information":"Daily Prices (open, high, low, close) and Volumes","2. Symbol":"IBM","3. Last Refreshed":"2026-12-30"},
"Time Series (Daily)":{
"2026-12-30":{"1. open":"284.7600","2. high":"288.5799","3. low":"282.8100","4. close":"285.5900","5. volume":"2643136"},
"2026-12-29":{"1. open":"282.3100","2. high":"285.1999","3. low":"281.5400","4. close":"284.8500","5. volume":"2210421"}}}"#;

const BTC: &str = r#"{"Meta Data":{"1. Information":"Daily Prices and Volumes for Digital Currency","2. Digital Currency Code":"BTC"},
"Time Series (Digital Currency Daily)":{
"2026-12-31":{"1. open":"47183.30000000","2. high":"48752.85000000","3. low":"47112.50000000","4. close":"48131.36000000","5. volume":"90.81413130"}}}"#;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn instrument(symbol: &str, exchange: &str, kind: HoldingKind) -> Instrument {
    Instrument {
        symbol: symbol.to_string(),
        exchange: exchange.to_string(),
        name: symbol.to_string(),
        kind,
        currency: CurrencyCode::Usd,
        quoted_in_pence: false,
    }
}

/// Answers every request with one status and body, and remembers what was asked.
struct Recorded {
    status: u16,
    body: &'static str,
    asked: Mutex<Vec<String>>,
}

async fn answering(status: u16, body: &'static str) -> (String, Arc<Recorded>) {
    let recorded = Arc::new(Recorded {
        status,
        body,
        asked: Mutex::default(),
    });
    let app = Router::new()
        .fallback(get(
            |State(r): State<Arc<Recorded>>, uri: axum::http::Uri| async move {
                r.asked.lock().unwrap().push(uri.to_string());
                (StatusCode::from_u16(r.status).unwrap(), r.body)
            },
        ))
        .with_state(recorded.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, recorded)
}

#[tokio::test]
async fn test_eodhd_us_closes_are_read() {
    let (url, recorded) = answering(200, AMZN).await;
    let closes = Eodhd::at(reqwest::Client::new(), url)
        .daily_closes(
            "demo",
            &instrument("AMZN", "US", HoldingKind::Stock),
            day(29),
        )
        .await
        .unwrap();
    assert_eq!(closes.len(), 2);
    assert_eq!(closes[1].day, day(30));
    assert_eq!(closes[1].price, dec_str("272.05"));
    assert_eq!(
        *recorded.asked.lock().unwrap(),
        ["/eod/AMZN.US?from=2026-12-29&fmt=json&api_token=demo"]
    );
}

#[tokio::test]
async fn test_eodhd_refusals_are_told_apart() {
    for (status, expected) in [
        (401, PriceSourceError::KeyRefused),
        (402, PriceSourceError::LimitReached),
        (429, PriceSourceError::LimitReached),
        (403, PriceSourceError::NotCovered),
        (404, PriceSourceError::NotCovered),
        (502, PriceSourceError::Unavailable),
        (200, PriceSourceError::Unreadable),
    ] {
        let (url, _) = answering(status, "Forbidden").await;
        let answer = Eodhd::at(reqwest::Client::new(), url)
            .daily_closes(
                "demo",
                &instrument("NOPE", "US", HoldingKind::Stock),
                day(1),
            )
            .await;
        assert_eq!(answer, Err(expected), "status {status}");
    }
    // Nobody listens there.
    let answer = Eodhd::at(reqwest::Client::new(), "http://127.0.0.1:1")
        .check_key("demo")
        .await;
    assert_eq!(answer, Err(PriceSourceError::Unavailable));
}

#[tokio::test]
async fn test_eodhd_search_puts_us_listings_first_and_drops_what_cannot_be_held() {
    let (url, recorded) = answering(200, SEARCH).await;
    let found = Eodhd::at(reqwest::Client::new(), url)
        .search("demo", "amazon / inc")
        .await
        .unwrap();
    let listed: Vec<String> = found
        .iter()
        .map(|m| {
            let kind = m.kind.as_str();
            format!("{}.{} {kind} {}", m.symbol, m.exchange, m.price_currency)
        })
        .collect();
    assert_eq!(
        listed,
        [
            "AMZN.US STOCK USD",
            "AMZ.XETRA STOCK EUR",
            "AMZI.LSE FUND GBX",
            "AMZN-USD.CC CRYPTO USD"
        ]
    );
    let asked = recorded.asked.lock().unwrap()[0].clone();
    assert!(asked.starts_with("/search/amazon%20%2F%20inc?"), "{asked}");
}

#[tokio::test]
async fn test_alpha_vantage_prices_are_read_oldest_first() {
    let (url, recorded) = answering(200, IBM).await;
    let source = AlphaVantage::at(reqwest::Client::new(), url);
    let ibm = instrument("IBM", "US", HoldingKind::Stock);
    let closes = source.daily_closes("demo", &ibm, day(29)).await.unwrap();
    assert_eq!(closes[0].day, day(29));
    assert_eq!(closes[1].price, dec_str("285.59"));
    let closes = source.daily_closes("demo", &ibm, day(30)).await.unwrap();
    assert_eq!(closes.len(), 1, "only from the day asked for");
    assert_eq!(
        recorded.asked.lock().unwrap()[0],
        "/query?function=TIME_SERIES_DAILY&symbol=IBM&apikey=demo"
    );

    let (url, recorded) = answering(200, BTC).await;
    let closes = AlphaVantage::at(reqwest::Client::new(), url)
        .daily_closes(
            "demo",
            &instrument("BTC-EUR", "CC", HoldingKind::Crypto),
            day(1),
        )
        .await
        .unwrap();
    assert_eq!(closes[0].price, dec_str("48131.36"));
    assert_eq!(
        recorded.asked.lock().unwrap()[0],
        "/query?function=DIGITAL_CURRENCY_DAILY&symbol=BTC&market=EUR&apikey=demo"
    );
}

#[test]
fn test_alpha_vantage_refusals_are_told_apart() {
    for (body, expected) in [
        (
            r#"{"Information":"The **demo** API key is for demo purposes only."}"#,
            PriceSourceError::NotCovered,
        ),
        (
            r#"{"Information":"Our standard API rate limit is 25 requests per day."}"#,
            PriceSourceError::LimitReached,
        ),
        (
            r#"{"Error Message":"the parameter apikey is invalid or missing."}"#,
            PriceSourceError::KeyRefused,
        ),
        (
            r#"{"Error Message":"Invalid API call."}"#,
            PriceSourceError::NotCovered,
        ),
        ("<html>", PriceSourceError::Unreadable),
    ] {
        assert_eq!(AlphaVantage::read_closes(body), Err(expected), "{body}");
    }
}
