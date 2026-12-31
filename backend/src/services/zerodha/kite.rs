//! Kite Connect, Zerodha's API. Docs: <https://kite.trade/docs/connect/v3/>
//!
//! ⛔ READ CALLS ONLY. The same key can place orders. Nothing here may, so there is no
//! general "send a request" function: only the token exchange and two holdings lists.

use bigdecimal::{BigDecimal, Signed};
use chrono::{DateTime, Days, FixedOffset, NaiveDate, NaiveTime, Utc};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::models::holding::Instrument;
use crate::services::price_source::{AMFI_EXCHANGE, is_isin};
use crate::types::{CurrencyCode, HoldingKind, ZerodhaProduct};
use crate::utils::decimal;

const API_URL: &str = "https://api.kite.trade";
const LOGIN_URL: &str = "https://kite.zerodha.com/connect/login";
const VERSION_HEADER: (&str, &str) = ("X-Kite-Version", "3");
/// Funds, exchange-traded ones included, have an ISIN that starts with this.
const FUND_ISIN: &str = "INF";

/// The key of the user's own Kite Connect app. No `Debug`, so it can't be logged.
#[derive(Clone, Serialize, Deserialize)]
pub struct AppKey {
    pub api_key: String,
    pub api_secret: String,
}

/// What a sign-in gives. No `Debug`, so the token can't be logged.
#[derive(Clone, Serialize, Deserialize)]
pub struct KiteSession {
    pub access_token: String,
    /// The Zerodha client the token belongs to.
    pub user_id: String,
}

/// Why Zerodha gave no answer. The texts are shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KiteError {
    /// The session ended. Expected every day, so this is no failure.
    #[error("Sign in to Zerodha again.")]
    SignInAgain,
    #[error("Zerodha didn't accept the API key and secret.")]
    KeyRefused,
    #[error("Zerodha got too many requests. Try again in a minute.")]
    RateLimited,
    #[error("Zerodha didn't answer. Try again in a few minutes.")]
    Unavailable,
    #[error("Zerodha sent an answer that could not be read. The units were not changed.")]
    Unreadable,
}

/// Units of one share or fund, the way Zerodha reports them.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldUnits {
    pub instrument: Instrument,
    pub units: BigDecimal,
    pub average_price: Option<BigDecimal>,
    pub last_price: Option<BigDecimal>,
    /// The day of `last_price`, for funds.
    pub last_price_day: Option<NaiveDate>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error_type: String,
}

/// A row of `/portfolio/holdings`, the fields used here.
#[derive(Deserialize)]
struct ShareRow {
    tradingsymbol: String,
    #[serde(default)]
    exchange: String,
    #[serde(default)]
    isin: String,
    /// Settled and not pledged.
    quantity: f64,
    /// Bought, but not delivered yet.
    #[serde(default)]
    t1_quantity: f64,
    /// Pledged as collateral. Still the user's, but no longer in `quantity`.
    #[serde(default)]
    collateral_quantity: f64,
    #[serde(default)]
    average_price: Option<f64>,
    #[serde(default)]
    last_price: Option<f64>,
}

/// A row of `/mf/holdings`, the fields used here. A fund has a row per folio.
#[derive(Deserialize)]
struct FundRow {
    /// The ISIN.
    tradingsymbol: String,
    #[serde(default)]
    fund: String,
    quantity: f64,
    /// Pledged units, taken to be left out of `quantity` as they are for shares.
    #[serde(default)]
    pledged_quantity: f64,
    #[serde(default)]
    average_price: Option<f64>,
    #[serde(default)]
    last_price: Option<f64>,
    #[serde(default)]
    last_price_date: Option<String>,
}

fn unreadable(problem: impl std::fmt::Display) -> KiteError {
    tracing::warn!("Zerodha sent an unreadable answer: {problem}");
    KiteError::Unreadable
}

fn number(value: f64) -> Result<BigDecimal, KiteError> {
    decimal::from_f64(value).map_err(unreadable)
}

/// A price, unless there is none: Zerodha may send 0 then.
fn price(value: Option<f64>) -> Option<BigDecimal> {
    decimal::from_f64(value?)
        .ok()
        .filter(BigDecimal::is_positive)
}

/// SHA-256 of the key, the request token and the secret, which proves the secret without
/// sending it.
pub fn checksum(key: &AppKey, request_token: &str) -> String {
    let text = [&key.api_key, request_token, &key.api_secret].concat();
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// When a session started now ends: at the next 6 AM in India.
pub fn session_end(now: DateTime<Utc>) -> DateTime<Utc> {
    const INDIA_SECONDS: i32 = 5 * 3600 + 30 * 60;
    let six = NaiveTime::from_hms_opt(6, 0, 0).expect("6 AM is a time");
    let india = FixedOffset::east_opt(INDIA_SECONDS).expect("5:30 is an offset");
    let local = now.with_timezone(&india).naive_local();
    let day = if local.time() < six {
        local.date()
    } else {
        local.date() + Days::new(1)
    };
    let offset = chrono::Duration::seconds(INDIA_SECONDS.into());
    (day.and_time(six) - offset).and_utc()
}

/// Where the user signs in. Zerodha sends them back to the address registered for the app,
/// with `state` among the parameters.
pub fn login_url(api_key: &str, state: &str) -> String {
    let params = format!("state={state}");
    format!(
        "{LOGIN_URL}?v=3&api_key={}&redirect_params={}",
        urlencoding::encode(api_key),
        urlencoding::encode(&params)
    )
}

/// Read the answer of `/portfolio/holdings`.
///
/// The units of a share are the settled ones, plus those bought in the last days, plus the
/// pledged ones: Zerodha moves shares between these numbers and never counts one twice.
/// Shares bought with borrowed money (`mtf`) are left out, because the loan is not in the
/// answer and they would count as the user's own.
pub fn read_shares(body: &str) -> Result<Vec<HeldUnits>, KiteError> {
    let rows: Envelope<Vec<ShareRow>> = serde_json::from_str(body).map_err(unreadable)?;
    let mut held = Vec::new();
    for row in rows.data {
        let units =
            number(row.quantity)? + number(row.t1_quantity)? + number(row.collateral_quantity)?;
        // The ISIN stays when a share moves to another series, and its ticker doesn't.
        let symbol = if is_isin(&row.isin) {
            row.isin
        } else {
            row.tradingsymbol.clone()
        };
        let kind = if symbol.starts_with(FUND_ISIN) {
            HoldingKind::Fund
        } else {
            HoldingKind::Stock
        };
        let exchange = if row.exchange == "BSE" { "BSE" } else { "NSE" };
        add(
            &mut held,
            HeldUnits {
                instrument: instrument(symbol, exchange, row.tradingsymbol, kind)?,
                units,
                average_price: price(row.average_price),
                last_price: price(row.last_price),
                last_price_day: None,
            },
        );
    }
    Ok(held)
}

/// Read the answer of `/mf/holdings`.
pub fn read_funds(body: &str) -> Result<Vec<HeldUnits>, KiteError> {
    let rows: Envelope<Vec<FundRow>> = serde_json::from_str(body).map_err(unreadable)?;
    let mut held = Vec::new();
    for row in rows.data {
        let units = number(row.quantity)? + number(row.pledged_quantity)?;
        let name = if row.fund.is_empty() {
            row.tradingsymbol.clone()
        } else {
            row.fund
        };
        let kind = HoldingKind::Fund;
        add(
            &mut held,
            HeldUnits {
                instrument: instrument(row.tradingsymbol, AMFI_EXCHANGE, name, kind)?,
                units,
                average_price: price(row.average_price),
                last_price: price(row.last_price),
                last_price_day: row
                    .last_price_date
                    .and_then(|day| NaiveDate::parse_from_str(day.get(..10)?, "%Y-%m-%d").ok()),
            },
        );
    }
    Ok(held)
}

fn instrument(
    symbol: String,
    exchange: &str,
    name: String,
    kind: HoldingKind,
) -> Result<Instrument, KiteError> {
    if symbol.is_empty() || symbol.chars().count() > 32 {
        return Err(unreadable("a holding without a usable symbol"));
    }
    Ok(Instrument {
        symbol,
        exchange: exchange.to_string(),
        name: name.chars().take(255).collect(),
        kind,
        currency: CurrencyCode::Inr,
        quoted_in_pence: false,
    })
}

/// Add a row to what is held: one fund can be in several folios, and one share can come in
/// two rows. Rows without units are what was sold today.
fn add(held: &mut Vec<HeldUnits>, row: HeldUnits) {
    if !row.units.is_positive() {
        return;
    }
    let Some(same) = held
        .iter_mut()
        .find(|h| h.instrument.symbol == row.instrument.symbol)
    else {
        held.push(row);
        return;
    };
    let total = &same.units + &row.units;
    same.average_price = match (&same.average_price, &row.average_price) {
        (Some(a), Some(b)) => Some(
            ((a * &same.units + b * &row.units) / &total)
                .with_scale(10)
                .normalized(),
        ),
        _ => None,
    };
    same.units = total;
    same.last_price = same.last_price.take().or(row.last_price);
    same.last_price_day = same.last_price_day.or(row.last_price_day);
}

/// What an error status means. `signing_in` is for the token exchange, which has no session
/// that could have ended.
fn refusal(status: StatusCode, body: &str, signing_in: bool) -> KiteError {
    let kind = serde_json::from_str::<ErrorBody>(body)
        .map(|e| e.error_type)
        .unwrap_or_default();
    tracing::warn!("Zerodha answered {status} ({kind:.40})");
    match status.as_u16() {
        429 => KiteError::RateLimited,
        400..=499 if signing_in => KiteError::KeyRefused,
        401 | 403 => KiteError::SignInAgain,
        _ if kind == "TokenException" => KiteError::SignInAgain,
        _ => KiteError::Unavailable,
    }
}

pub struct Kite {
    client: Client,
    api_url: String,
}

impl Kite {
    pub fn new(client: Client) -> Self {
        Self::at(client, API_URL)
    }

    /// Kite at another address, for tests.
    pub fn at(client: Client, api_url: impl Into<String>) -> Self {
        Self {
            client,
            api_url: api_url.into(),
        }
    }

    /// Finish a sign-in: exchange the one-time token for a session.
    pub async fn start_session(
        &self,
        key: &AppKey,
        request_token: &str,
    ) -> Result<KiteSession, KiteError> {
        let request = self
            .client
            .post(format!("{}/session/token", self.api_url))
            .form(&[
                ("api_key", key.api_key.as_str()),
                ("request_token", request_token),
                ("checksum", &checksum(key, request_token)),
            ]);
        let body = send(request, true).await?;
        let session: Envelope<KiteSession> = parse(&body)?;
        if session.data.access_token.is_empty() || session.data.user_id.is_empty() {
            return Err(unreadable("a session without a token or a user"));
        }
        Ok(session.data)
    }

    /// Everything held on one of the two products.
    pub async fn holdings(
        &self,
        api_key: &str,
        session: &KiteSession,
        product: ZerodhaProduct,
    ) -> Result<Vec<HeldUnits>, KiteError> {
        let path = match product {
            ZerodhaProduct::Kite => "/portfolio/holdings",
            ZerodhaProduct::Coin => "/mf/holdings",
        };
        let request = self.client.get(format!("{}{path}", self.api_url)).header(
            "Authorization",
            format!("token {api_key}:{}", session.access_token),
        );
        let body = send(request, false).await?;
        match product {
            ZerodhaProduct::Kite => read_shares(&body),
            ZerodhaProduct::Coin => read_funds(&body),
        }
    }
}

/// Like `serde_json::from_str`, for a body that holds a token: the error doesn't quote it.
fn parse<T: DeserializeOwned>(body: &str) -> Result<T, KiteError> {
    serde_json::from_str(body).map_err(|e| unreadable(format!("line {}", e.line())))
}

async fn send(request: RequestBuilder, signing_in: bool) -> Result<String, KiteError> {
    let unavailable = |e: reqwest::Error| {
        tracing::warn!("Zerodha did not answer: {}", e.without_url());
        KiteError::Unavailable
    };
    let (name, version) = VERSION_HEADER;
    let response = request
        .header(name, version)
        .send()
        .await
        .map_err(unavailable)?;
    let status = response.status();
    let body = response.text().await.map_err(unavailable)?;
    if status.is_success() {
        Ok(body)
    } else {
        Err(refusal(status, &body, signing_in))
    }
}
