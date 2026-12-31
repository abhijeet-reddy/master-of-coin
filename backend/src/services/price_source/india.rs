//! Indian prices, free and without a key (#425): the daily price files of the NSE and the
//! BSE, and the fund prices AMFI publishes.
//!
//! Each file holds a whole market, so it is fetched once and kept for the symbols that are
//! asked for next. Instruments are looked up by ISIN, which stays the same when a share
//! moves to another trading series. A ticker works too.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bigdecimal::{BigDecimal, Signed};
use chrono::{Datelike, Days, NaiveDate, Utc, Weekday};
use reqwest::{Client, StatusCode, header::USER_AGENT};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::models::holding::{Instrument, InstrumentMatch};
use crate::types::PriceSourceType;

use super::{AMFI_EXCHANGE, DailyClose, PriceSource, PriceSourceError};

const NSE_URL: &str = "https://nsearchives.nseindia.com";
const BSE_URL: &str = "https://www.bseindia.com";
const AMFI_URL: &str = "https://portal.amfiindia.com";
const AGENT: &str = "master-of-coin";

/// How many days back a price file is looked for: over the longest run of holidays.
const FILE_DAYS: u64 = 7;
/// Files kept in memory. A week of both exchanges is 10.
const MAX_FILES: usize = 12;
/// A missing file may only be late, and AMFI's file changes during the day.
const KEEP_FOR: Duration = Duration::from_secs(60 * 60);
/// More than ten times the size of today's files.
const MAX_UNZIPPED: u64 = 32 * 1024 * 1024;

fn unreadable(source: &str, problem: impl std::fmt::Display) -> PriceSourceError {
    tracing::warn!("{source} sent a price file that could not be read: {problem}");
    PriceSourceError::Unreadable
}

fn positive(price: &str) -> Option<BigDecimal> {
    price.trim().parse().ok().filter(BigDecimal::is_positive)
}

/// Fetch a file. `None` when there is none, as on a holiday.
async fn download(
    client: &Client,
    source: &str,
    url: &str,
) -> Result<Option<Vec<u8>>, PriceSourceError> {
    let unavailable = |e: reqwest::Error| {
        tracing::warn!("{source} did not answer: {e}");
        PriceSourceError::Unavailable
    };
    let response = client
        .get(url)
        .header(USER_AGENT, AGENT)
        .send()
        .await
        .map_err(unavailable)?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(None),
        status if !status.is_success() => {
            tracing::warn!("{source} answered {status}");
            return Err(PriceSourceError::Unavailable);
        }
        _ => {}
    }
    Ok(Some(response.bytes().await.map_err(unavailable)?.to_vec()))
}

// ------------------------------------------------------------- the exchanges

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exchange {
    Nse,
    Bse,
}

/// One row of a price file, the fields used here. Both exchanges use the same columns.
#[derive(Debug, Deserialize)]
struct PriceRow {
    #[serde(rename = "TradDt")]
    day: NaiveDate,
    #[serde(rename = "ISIN")]
    isin: String,
    #[serde(rename = "TckrSymb")]
    ticker: String,
    #[serde(rename = "SctySrs")]
    series: String,
    /// Text, because the csv crate would read a decimal through a binary number.
    #[serde(rename = "ClsPric")]
    close: String,
}

/// The closing prices of one exchange on one day, by ISIN and by ticker.
#[derive(Debug, Default)]
pub struct DayPrices(HashMap<String, DailyClose>);

impl DayPrices {
    /// Read the CSV of either exchange. `None` when it is a web page instead, which is how
    /// the BSE says that it has no file for the day.
    pub fn read(body: &[u8]) -> Result<Option<Self>, PriceSourceError> {
        if !body.starts_with(b"TradDt,") {
            return Ok(None);
        }
        let mut prices = HashMap::new();
        for row in csv::Reader::from_reader(body).deserialize() {
            let row: PriceRow = row.map_err(|e| unreadable("An Indian exchange", e))?;
            let Some(price) = positive(&row.close) else {
                continue;
            };
            let close = DailyClose {
                day: row.day,
                price,
            };
            // The main series counts where one share trades in several.
            for name in [row.isin, row.ticker] {
                if name.is_empty() {
                    continue;
                }
                if row.series == "EQ" {
                    prices.insert(name, close.clone());
                } else {
                    prices.entry(name).or_insert_with(|| close.clone());
                }
            }
        }
        Ok(Some(Self(prices)))
    }

    /// [`Self::read`] for the NSE, which sends its CSV zipped.
    pub fn read_zipped(body: &[u8]) -> Result<Option<Self>, PriceSourceError> {
        if !body.starts_with(b"PK") {
            return Ok(None);
        }
        let failed = |e: &dyn std::fmt::Display| unreadable("NSE", e);
        let mut archive = zip::ZipArchive::new(Cursor::new(body)).map_err(|e| failed(&e))?;
        let file = archive.by_index(0).map_err(|e| failed(&e))?;
        let mut csv = Vec::new();
        file.take(MAX_UNZIPPED)
            .read_to_end(&mut csv)
            .map_err(|e| failed(&e))?;
        Self::read(&csv)
    }

    pub fn get(&self, symbol: &str) -> Option<&DailyClose> {
        self.0.get(symbol)
    }
}

type Kept<T> = (Instant, Option<Arc<T>>);

/// The closing prices of shares and exchange-traded funds listed in India.
pub struct IndiaExchanges {
    client: Client,
    nse_url: String,
    bse_url: String,
    files: Mutex<HashMap<(Exchange, NaiveDate), Kept<DayPrices>>>,
}

impl IndiaExchanges {
    pub fn new(client: Client) -> Self {
        Self::at(client, NSE_URL, BSE_URL)
    }

    /// The exchanges at other addresses, for tests.
    pub fn at(client: Client, nse_url: impl Into<String>, bse_url: impl Into<String>) -> Self {
        Self {
            client,
            nse_url: nse_url.into(),
            bse_url: bse_url.into(),
            files: Mutex::default(),
        }
    }

    /// The prices of one day. The lock is held while a file is fetched, so symbols asked
    /// for at once don't each fetch it.
    async fn day(
        &self,
        exchange: Exchange,
        day: NaiveDate,
    ) -> Result<Option<Arc<DayPrices>>, PriceSourceError> {
        let mut files = self.files.lock().await;
        if let Some((at, prices)) = files.get(&(exchange, day))
            && (prices.is_some() || at.elapsed() < KEEP_FOR)
        {
            return Ok(prices.clone());
        }
        let date = day.format("%Y%m%d");
        let prices = match exchange {
            Exchange::Nse => {
                let url = format!(
                    "{}/content/cm/BhavCopy_NSE_CM_0_0_0_{date}_F_0000.csv.zip",
                    self.nse_url
                );
                match download(&self.client, "NSE", &url).await? {
                    Some(body) => DayPrices::read_zipped(&body)?,
                    None => None,
                }
            }
            Exchange::Bse => {
                let url = format!(
                    "{}/download/BhavCopy/Equity/BhavCopy_BSE_CM_0_0_0_{date}_F_0000.CSV",
                    self.bse_url
                );
                match download(&self.client, "BSE", &url).await? {
                    Some(body) => DayPrices::read(&body)?,
                    None => None,
                }
            }
        }
        .map(Arc::new);
        if files.len() >= MAX_FILES {
            files.clear();
        }
        files.insert((exchange, day), (Instant::now(), prices.clone()));
        Ok(prices)
    }

    /// The close of one day at the exchange the instrument is listed on, or at the other
    /// one if it wasn't traded there.
    async fn close(
        &self,
        instrument: &Instrument,
        day: NaiveDate,
    ) -> Result<Option<DailyClose>, PriceSourceError> {
        let exchanges = if instrument.exchange == "BSE" {
            [Exchange::Bse, Exchange::Nse]
        } else {
            [Exchange::Nse, Exchange::Bse]
        };
        let mut failed = None;
        for exchange in exchanges {
            match self.day(exchange, day).await {
                Ok(Some(prices)) => {
                    if let Some(close) = prices.get(&instrument.symbol) {
                        return Ok(Some(close.clone()));
                    }
                }
                Ok(None) => {}
                Err(e) => failed = Some(e),
            }
        }
        failed.map_or(Ok(None), Err)
    }
}

#[async_trait]
impl PriceSource for IndiaExchanges {
    fn source(&self) -> PriceSourceType {
        PriceSourceType::IndiaExchanges
    }

    fn needs_key(&self) -> bool {
        false
    }

    fn covers(&self, instrument: &Instrument) -> bool {
        matches!(instrument.exchange.as_str(), "NSE" | "BSE")
    }

    /// One file a day, so this goes back a week at most, and to the latest close only when
    /// more than that is missing.
    async fn daily_closes(
        &self,
        _key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        let today = Utc::now().date_naive();
        let week_ago = today - Days::new(FILE_DAYS);
        let latest_only = from < week_ago;
        let mut closes = Vec::new();
        let mut failed = None;
        for day in (1..=FILE_DAYS).map(|back| today - Days::new(back)) {
            if day < from || (latest_only && !closes.is_empty()) {
                break;
            }
            if matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
                continue;
            }
            match self.close(instrument, day).await {
                Ok(close) => closes.extend(close),
                // The days before it are still worth having.
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        match failed {
            Some(e) if closes.is_empty() => Err(e),
            _ => {
                closes.reverse();
                Ok(closes)
            }
        }
    }

    async fn search(&self, _: &str, _: &str) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        Err(PriceSourceError::NotCovered)
    }

    async fn check_key(&self, _: &str) -> Result<(), PriceSourceError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------- AMFI

/// The latest price of every Indian mutual fund, by ISIN.
#[derive(Debug, Default)]
pub struct FundPrices(HashMap<String, DailyClose>);

impl FundPrices {
    /// Read `NAVAll.txt`: rows separated by semicolons, between the names of fund houses.
    /// A fund has one ISIN for payouts or growth, and may have one for reinvesting.
    pub fn read(body: &str) -> Result<Self, PriceSourceError> {
        let mut lines = body.lines();
        let header = lines.next().unwrap_or_default();
        let columns: Vec<&str> = header.split(';').map(str::trim).collect();
        let column = |name: &str| columns.iter().position(|c| c.eq_ignore_ascii_case(name));
        let (Some(nav), Some(date)) = (column("Net Asset Value"), column("Date")) else {
            return Err(unreadable("AMFI", "unexpected columns"));
        };
        let isins: Vec<usize> = (0..columns.len())
            .filter(|i| columns[*i].starts_with("ISIN"))
            .collect();
        let mut prices = HashMap::new();
        for line in lines {
            let fields: Vec<&str> = line.split(';').map(str::trim).collect();
            if fields.len() != columns.len() {
                continue;
            }
            // Funds without a price say "N.A.".
            let (Some(price), Ok(day)) = (
                positive(fields[nav]),
                NaiveDate::parse_from_str(fields[date], "%d-%b-%Y"),
            ) else {
                continue;
            };
            for isin in isins
                .iter()
                .map(|i| fields[*i])
                .filter(|isin| isin.len() == 12)
            {
                prices.insert(
                    isin.to_string(),
                    DailyClose {
                        day,
                        price: price.clone(),
                    },
                );
            }
        }
        if prices.is_empty() {
            return Err(unreadable("AMFI", "no prices"));
        }
        Ok(Self(prices))
    }

    pub fn get(&self, isin: &str) -> Option<&DailyClose> {
        self.0.get(isin)
    }
}

/// The prices of India's mutual funds, published by their association.
pub struct Amfi {
    client: Client,
    base_url: String,
    file: Mutex<Option<(Instant, Arc<FundPrices>)>>,
}

impl Amfi {
    pub fn new(client: Client) -> Self {
        Self::at(client, AMFI_URL)
    }

    /// AMFI at another address, for tests.
    pub fn at(client: Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            file: Mutex::default(),
        }
    }

    async fn prices(&self) -> Result<Arc<FundPrices>, PriceSourceError> {
        let mut file = self.file.lock().await;
        if let Some((at, prices)) = file.as_ref()
            && at.elapsed() < KEEP_FOR
        {
            return Ok(prices.clone());
        }
        let url = format!("{}/spages/NAVAll.txt", self.base_url);
        let body = download(&self.client, "AMFI", &url)
            .await?
            .ok_or(PriceSourceError::Unavailable)?;
        let prices = Arc::new(FundPrices::read(&String::from_utf8_lossy(&body))?);
        *file = Some((Instant::now(), prices.clone()));
        Ok(prices)
    }
}

#[async_trait]
impl PriceSource for Amfi {
    fn source(&self) -> PriceSourceType {
        PriceSourceType::Amfi
    }

    fn needs_key(&self) -> bool {
        false
    }

    fn covers(&self, instrument: &Instrument) -> bool {
        instrument.exchange == AMFI_EXCHANGE
    }

    /// The latest price only: the file has no earlier ones.
    async fn daily_closes(
        &self,
        _key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        let prices = self.prices().await?;
        Ok(prices
            .get(&instrument.symbol)
            .filter(|close| close.day >= from)
            .cloned()
            .into_iter()
            .collect())
    }

    async fn search(&self, _: &str, _: &str) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        Err(PriceSourceError::NotCovered)
    }

    async fn check_key(&self, _: &str) -> Result<(), PriceSourceError> {
        Ok(())
    }
}
