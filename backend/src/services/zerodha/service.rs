//! Signing in to Zerodha, and what is stored when units are read (#425).

use std::collections::HashSet;
use std::sync::Arc;

use bigdecimal::{BigDecimal, Zero};
use chrono::Utc;
use diesel::PgConnection;
use uuid::Uuid;

use super::kite::{AppKey, HeldUnits, Kite, KiteError, KiteSession, login_url, session_end};
use crate::{
    AppState, DbPool,
    errors::ApiError,
    models::{
        account::Account,
        holding::{Holding, NewHolding, NewHoldingChange, NewValuePeriod},
        investment_provider::{InvestmentProviderRecord, NewInvestmentProvider},
        zerodha::{
            ZerodhaCallbackQuery, ZerodhaConnection, ZerodhaSignInRequest, ZerodhaSignInResponse,
        },
    },
    repositories::{
        holding, in_transaction, investment_provider,
        unit_value::{self, Prices, ValuedAccount},
        zerodha,
    },
    services::{
        account_service::ensure_not_archived, holding_service, price_service::PriceService,
    },
    types::{
        AccountType, CurrencyCode, HoldingChangeKind, InvestmentProviderType, PriceSourceType,
        ValueMethod, ZerodhaProduct,
    },
    utils::{
        encryption,
        oauth_state::{ZerodhaState, create_zerodha_state, verify_zerodha_state},
    },
};

/// Note on every change that comes from Zerodha.
const NOTE: &str = "Read from Zerodha";
const MAX_KEY: usize = 200;

/// How a sign-in ended. The web app has the words for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackOutcome {
    Connected,
    /// Signed in, but the units of this account could not be read.
    NotRead,
    /// The user left Zerodha's page without signing in.
    Cancelled,
    /// The link back was changed, or is too old.
    Expired,
    KeyRefused,
    /// Signed in as somebody else than the connected accounts belong to.
    OtherClient,
    /// Another account follows the same product already.
    Duplicate,
    /// Zerodha didn't answer.
    Unavailable,
    Failed,
}

impl CallbackOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::NotRead => "not_read",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::KeyRefused => "key_refused",
            Self::OtherClient => "other_client",
            Self::Duplicate => "duplicate",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
        }
    }
}

impl From<KiteError> for CallbackOutcome {
    fn from(e: KiteError) -> Self {
        match e {
            KiteError::KeyRefused => Self::KeyRefused,
            KiteError::RateLimited | KiteError::Unavailable => Self::Unavailable,
            KiteError::SignInAgain | KiteError::Unreadable => Self::NotRead,
        }
    }
}

/// What reading the units of one account came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    Read,
    SignInNeeded,
    Failed(String),
}

/// A session with the key it belongs to.
struct Access {
    api_key: String,
    session: KiteSession,
    /// As stored, to forget exactly this one.
    stored: String,
}

/// What is held, with a price stored for each.
struct Priced {
    held: Vec<HeldUnits>,
    rate: BigDecimal,
    /// Names of what has no price at all, so its value is unknown.
    left_out: Vec<String>,
}

#[derive(Clone)]
pub struct ZerodhaService {
    pool: DbPool,
    kite: Arc<Kite>,
    prices: PriceService,
    /// The request is only being rehearsed (#114): Zerodha is not asked, because the real
    /// run follows at once.
    rehearsal: bool,
}

fn invalid<T>(text: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::Validation(text.into()))
}

fn encrypt<T: serde::Serialize>(secret: &T) -> Result<String, ApiError> {
    let json = serde_json::to_value(secret).map_err(|_| ApiError::Internal)?;
    encryption::encrypt_credentials(&json).map_err(|e| {
        tracing::error!("Failed to encrypt a Zerodha secret: {}", e);
        ApiError::Internal
    })
}

fn decrypt<T: serde::de::DeserializeOwned>(encrypted: &str) -> Result<T, ApiError> {
    let json = encryption::decrypt_credentials(encrypted).map_err(|e| {
        tracing::error!("Failed to decrypt a Zerodha secret: {}", e);
        ApiError::Internal
    })?;
    // The error could quote what it failed on.
    serde_json::from_value(json).map_err(|_| ApiError::Internal)
}

impl ZerodhaService {
    pub fn new(pool: DbPool, kite: Arc<Kite>, prices: PriceService) -> Self {
        Self {
            pool,
            kite,
            prices,
            rehearsal: false,
        }
    }

    pub fn of(state: &AppState) -> Self {
        Self {
            rehearsal: state.external_writes.rehearsal().is_some(),
            ..Self::new(
                state.db.clone(),
                state.zerodha.clone(),
                PriceService::of(state),
            )
        }
    }

    async fn connection(&self, user_id: Uuid) -> Result<Option<ZerodhaConnection>, ApiError> {
        in_transaction(&self.pool, "Zerodha connection", move |conn| {
            zerodha::find_conn(conn, user_id)
        })
        .await
    }

    async fn linked(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<(InvestmentProviderRecord, Account)>, ApiError> {
        in_transaction(&self.pool, "Zerodha accounts", move |conn| {
            zerodha::linked_conn(conn, user_id)
        })
        .await
    }

    /// Whether units can be read without the user signing in.
    pub async fn signed_in(&self, user_id: Uuid) -> Result<bool, ApiError> {
        Ok(self
            .connection(user_id)
            .await?
            .is_some_and(|c| c.live_session(Utc::now()).is_some()))
    }

    fn access(connection: &ZerodhaConnection) -> Result<Option<Access>, ApiError> {
        let (Some(app_key), Some(stored)) =
            (&connection.app_key, connection.live_session(Utc::now()))
        else {
            return Ok(None);
        };
        Ok(Some(Access {
            api_key: decrypt::<AppKey>(app_key)?.api_key,
            session: decrypt(stored)?,
            stored: stored.to_string(),
        }))
    }

    // --------------------------------------------------------------- sign in

    /// Connect an account to Zerodha, or read its units again. When today's session still
    /// works that happens right away; otherwise the answer says where to sign in.
    pub async fn sign_in(
        &self,
        user_id: Uuid,
        request: ZerodhaSignInRequest,
    ) -> Result<ZerodhaSignInResponse, ApiError> {
        let account =
            holding_service::owned_account(&self.pool, user_id, request.account_id).await?;
        let product = self
            .check_account(user_id, &account, request.product)
            .await?;
        let new_key = self.read_key(request.api_key, request.api_secret)?;
        let connection = self.connection(user_id).await?;

        let api_key = match (
            &new_key,
            connection.as_ref().and_then(|c| c.app_key.as_ref()),
        ) {
            (Some(key), _) => {
                let encrypted = encrypt(key)?;
                in_transaction(&self.pool, "store Zerodha key", move |conn| {
                    zerodha::set_new_app_key_conn(conn, user_id, &encrypted)
                })
                .await?;
                key.api_key.clone()
            }
            (None, Some(stored)) => decrypt::<AppKey>(stored)?.api_key,
            (None, None) => {
                return invalid("Enter the API key and API secret of your Zerodha app.");
            }
        };
        if self.rehearsal {
            return Ok(ZerodhaSignInResponse { login_url: None });
        }

        if new_key.is_none()
            && let Some(connection) = &connection
            && let Some(access) = Self::access(connection)?
        {
            let client = access.session.user_id.clone();
            match self
                .connect_and_read(user_id, &account, product, &client, &access)
                .await?
            {
                ReadOutcome::Read => return Ok(ZerodhaSignInResponse { login_url: None }),
                ReadOutcome::Failed(problem) => return Err(ApiError::External(problem)),
                ReadOutcome::SignInNeeded => {}
            }
        }

        let state = ZerodhaState {
            user_id,
            account_id: account.id,
            product,
            new_key: new_key.is_some(),
        };
        let state = create_zerodha_state(state, Utc::now()).map_err(|e| {
            tracing::error!("Failed to create a Zerodha state: {}", e);
            ApiError::Internal
        })?;
        Ok(ZerodhaSignInResponse {
            login_url: Some(login_url(&api_key, &state)),
        })
    }

    /// Whether the account can follow Zerodha, and which product it follows.
    async fn check_account(
        &self,
        user_id: Uuid,
        account: &Account,
        wanted: Option<ZerodhaProduct>,
    ) -> Result<ZerodhaProduct, ApiError> {
        if account.account_type != AccountType::Investment {
            return invalid("Only investment accounts can be connected to Zerodha.");
        }
        ensure_not_archived(account)?;
        if account.currency != CurrencyCode::Inr {
            return invalid("Zerodha holds everything in rupees, so the account must be in INR.");
        }
        let link = investment_provider::find_by_account_id(&self.pool, account.id).await?;
        if let Some(link) = link {
            return match link.product {
                Some(product) if wanted.is_none_or(|wanted| wanted == product) => Ok(product),
                _ => invalid("This account already has a connected provider. Disconnect it first."),
            };
        }
        let Some(product) = wanted else {
            return invalid("Choose Kite or Coin.");
        };
        if let Some((_, other)) = self
            .linked(user_id)
            .await?
            .iter()
            .find(|(link, _)| link.product == Some(product))
        {
            return Err(ApiError::Conflict(format!(
                "\"{}\" already follows your {} holdings. Disconnect it first.",
                other.name,
                product.label()
            )));
        }
        let account_id = account.id;
        let awaits_units = in_transaction(&self.pool, "unvested units", move |conn| {
            Ok(
                unit_value::load_account_conn(conn, account_id, Prices::Latest)?
                    .is_some_and(|valued| valued.is_units() && !valued.vests().is_empty()),
            )
        })
        .await?;
        if awaits_units {
            return invalid(
                "This account has a vesting schedule. Remove the schedule, or use another account.",
            );
        }
        Ok(product)
    }

    fn read_key(
        &self,
        api_key: Option<String>,
        api_secret: Option<String>,
    ) -> Result<Option<AppKey>, ApiError> {
        let clean =
            |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        match (clean(api_key), clean(api_secret)) {
            (None, None) => Ok(None),
            (Some(api_key), Some(api_secret))
                if [&api_key, &api_secret]
                    .iter()
                    .all(|t| t.len() <= MAX_KEY && t.chars().all(|c| c.is_ascii_graphic())) =>
            {
                Ok(Some(AppKey {
                    api_key,
                    api_secret,
                }))
            }
            (Some(_), Some(_)) => invalid("This is not a Zerodha API key and secret."),
            _ => invalid("Enter both the API key and the API secret."),
        }
    }

    /// The user comes back from Zerodha. Answers with the account the sign-in was started
    /// for, when that can be told.
    pub async fn finish_sign_in(
        &self,
        query: ZerodhaCallbackQuery,
    ) -> (Option<Uuid>, CallbackOutcome) {
        let state = match verify_zerodha_state(&query.state.unwrap_or_default(), Utc::now()) {
            Ok(state) => state,
            Err(e) => {
                tracing::warn!("Refused a Zerodha callback: {}", e);
                return (None, CallbackOutcome::Expired);
            }
        };
        let account_id = state.account_id;
        let token = query.request_token.filter(|token| !token.is_empty());
        let (Some(token), true) = (token, query.status.as_deref() != Some("error")) else {
            return (Some(account_id), CallbackOutcome::Cancelled);
        };
        let outcome = self.start_session(state, &token).await.unwrap_or_else(|e| {
            tracing::error!("A Zerodha sign-in for account {} failed: {}", account_id, e);
            match e {
                ApiError::Conflict(_) => CallbackOutcome::Duplicate,
                _ => CallbackOutcome::Failed,
            }
        });
        (Some(account_id), outcome)
    }

    async fn start_session(
        &self,
        state: ZerodhaState,
        request_token: &str,
    ) -> Result<CallbackOutcome, ApiError> {
        let user_id = state.user_id;
        // Things may have changed while the user was away.
        let account = holding_service::owned_account(&self.pool, user_id, state.account_id).await?;
        self.check_account(user_id, &account, Some(state.product))
            .await?;
        let Some(connection) = self.connection(user_id).await? else {
            return Ok(CallbackOutcome::Expired);
        };
        let app_key = if state.new_key {
            connection.new_app_key
        } else {
            connection.app_key
        };
        let Some(app_key) = app_key else {
            return Ok(CallbackOutcome::Expired);
        };
        let key: AppKey = decrypt(&app_key)?;
        let session = match self.kite.start_session(&key, request_token).await {
            Ok(session) => session,
            Err(e) => return Ok(e.into()),
        };

        // The units of the connected accounts would be replaced by somebody else's.
        let client = session.user_id.clone();
        if connection.client_id.is_some_and(|known| known != client)
            && !self.linked(user_id).await?.is_empty()
        {
            return Ok(CallbackOutcome::OtherClient);
        }

        let access = Access {
            api_key: key.api_key,
            stored: encrypt(&session)?,
            session,
        };
        let (stored, client_id) = (access.stored.clone(), client.clone());
        in_transaction(&self.pool, "store Zerodha session", move |conn| {
            let ends_at = session_end(Utc::now());
            zerodha::set_session_conn(conn, user_id, &app_key, &stored, ends_at, &client_id)
        })
        .await?;

        let read = self
            .connect_and_read(user_id, &account, state.product, &client, &access)
            .await?;
        Ok(match read {
            ReadOutcome::Read => CallbackOutcome::Connected,
            ReadOutcome::SignInNeeded | ReadOutcome::Failed(_) => CallbackOutcome::NotRead,
        })
    }

    /// Connect the account if it isn't yet, and read the units of every connected account:
    /// one sign-in serves both. The outcome is the one of `account`.
    async fn connect_and_read(
        &self,
        user_id: Uuid,
        account: &Account,
        product: ZerodhaProduct,
        client: &str,
        access: &Access,
    ) -> Result<ReadOutcome, ApiError> {
        let connected = investment_provider::find_by_account_id(&self.pool, account.id)
            .await?
            .is_some();
        if !connected {
            // The key is refused here before anything is stored, if it can't read this.
            if let Err(e) = self
                .kite
                .holdings(&access.api_key, &access.session, product)
                .await
            {
                return self.failed(user_id, access, e).await;
            }
            investment_provider::create(
                &self.pool,
                NewInvestmentProvider {
                    user_id,
                    account_id: account.id,
                    provider_type: InvestmentProviderType::Zerodha,
                    // The key is shared, so it is in `zerodha_connections`.
                    credentials: serde_json::json!({}),
                    is_active: true,
                    // Kite and Coin of one client are two accounts (#390).
                    external_account_ref: Some(format!("{}:{client}", product.as_str())),
                    product: Some(product),
                },
            )
            .await?;
        }
        let outcomes = self.read_all(user_id, None, access).await?;
        Ok(outcomes
            .into_iter()
            .find(|(id, _)| *id == account.id)
            .map_or(
                ReadOutcome::Failed("The account is gone.".into()),
                |(_, o)| o,
            ))
    }

    // ------------------------------------------------------------------ read

    /// Read the units of the user's connected accounts, or of one, with the session there
    /// is. Used by the portfolio sync, which nobody watches: no session is no failure.
    pub async fn read(
        &self,
        user_id: Uuid,
        only: Option<Uuid>,
    ) -> Result<Vec<(Uuid, ReadOutcome)>, ApiError> {
        let access = match self.connection(user_id).await? {
            Some(connection) => Self::access(&connection)?,
            None => None,
        };
        match access {
            Some(access) => self.read_all(user_id, only, &access).await,
            None => Ok(self
                .linked(user_id)
                .await?
                .into_iter()
                .filter(|(_, account)| only.is_none_or(|id| id == account.id))
                .map(|(_, account)| (account.id, ReadOutcome::SignInNeeded))
                .collect()),
        }
    }

    async fn read_all(
        &self,
        user_id: Uuid,
        only: Option<Uuid>,
        access: &Access,
    ) -> Result<Vec<(Uuid, ReadOutcome)>, ApiError> {
        let mut outcomes = Vec::new();
        let mut seen = HashSet::new();
        for (link, account) in self.linked(user_id).await? {
            let Some(product) = link.product else {
                continue;
            };
            let first = seen.insert(product);
            if only.is_some_and(|id| id != account.id) {
                continue;
            }
            let outcome = if first {
                self.read_account(&link, &account, product, access).await?
            } else {
                // Possible once an archived account comes back.
                ReadOutcome::Failed(format!(
                    "Another account already follows your {} holdings. Disconnect one of them.",
                    product.label()
                ))
            };
            if let ReadOutcome::Failed(problem) = &outcome {
                let (id, problem) = (link.id, problem.clone());
                in_transaction(&self.pool, "note a failed read", move |conn| {
                    zerodha::mark_problem_conn(conn, id, &problem)
                })
                .await?;
            }
            outcomes.push((account.id, outcome));
        }
        Ok(outcomes)
    }

    async fn read_account(
        &self,
        link: &InvestmentProviderRecord,
        account: &Account,
        product: ZerodhaProduct,
        access: &Access,
    ) -> Result<ReadOutcome, ApiError> {
        let held = match self
            .kite
            .holdings(&access.api_key, &access.session, product)
            .await
        {
            Ok(held) => held,
            Err(e) => return self.failed(account.user_id, access, e).await,
        };
        // Before anything is locked: a price source may have to answer.
        let priced = self.price(account, held).await?;
        let (user_id, account_id, link_id) = (account.user_id, account.id, link.id);
        let count = priced.held.len();
        in_transaction(&self.pool, "store units", move |conn| {
            let problem = left_out_text(&priced.left_out);
            holding::lock_account_conn(conn, user_id, account_id)?;
            if !zerodha::mark_read_conn(conn, link_id, problem.as_deref())? {
                return Err(ApiError::Conflict(
                    "The account was disconnected in the meantime.".to_string(),
                ));
            }
            store_units(conn, account_id, priced)
        })
        .await?;
        tracing::info!("Read {} holdings for account {}", count, account_id);
        Ok(ReadOutcome::Read)
    }

    async fn failed(
        &self,
        user_id: Uuid,
        access: &Access,
        e: KiteError,
    ) -> Result<ReadOutcome, ApiError> {
        if e != KiteError::SignInAgain {
            return Ok(ReadOutcome::Failed(e.to_string()));
        }
        let stored = access.stored.clone();
        in_transaction(&self.pool, "forget Zerodha session", move |conn| {
            zerodha::clear_session_conn(conn, user_id, &stored)
        })
        .await?;
        Ok(ReadOutcome::SignInNeeded)
    }

    /// Make sure that everything held has a price: Zerodha's last one for shares, the
    /// official one of the day for funds, and if there is neither, what the user paid.
    async fn price(&self, account: &Account, held: Vec<HeldUnits>) -> Result<Priced, ApiError> {
        let user_id = account.user_id;
        let today = Utc::now().date_naive();
        let rate = self
            .prices
            .rate(CurrencyCode::Inr, account.currency)
            .await?;
        let mut priced = Priced {
            held: Vec::new(),
            rate,
            left_out: Vec::new(),
        };
        for units in held {
            let instrument = &units.instrument;
            // A fund's price is a day or more old here, and Zerodha rarely says which day.
            let live = instrument.exchange != crate::services::price_source::AMFI_EXCHANGE;
            let last = units.last_price.as_ref();
            let known = match last.filter(|_| live) {
                Some(_) => false,
                None => self.prices.ensure_price(user_id, instrument).await?.is_ok(),
            };
            let fallback = match (known, last, units.average_price.as_ref()) {
                (true, _, _) => None,
                (false, Some(last), _) => Some((
                    last,
                    units.last_price_day.unwrap_or(today).min(today),
                    PriceSourceType::Zerodha,
                )),
                (false, None, Some(paid)) => Some((paid, today, PriceSourceType::Cost)),
                (false, None, None) => {
                    priced.left_out.push(instrument.name.clone());
                    continue;
                }
            };
            if let Some((price, day, source)) = fallback {
                self.prices
                    .store_price(user_id, instrument, price, day, source)
                    .await?;
            }
            priced.held.push(units);
        }
        Ok(priced)
    }
}

fn left_out_text(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| {
        format!(
            "There is no price for {}, so the value does not include it.",
            names.join(", ")
        )
    })
}

/// Make the account hold exactly what was read. The first time, that starts its units x
/// price period. Uninvested cash stays out, as for Trading 212: money moved into the
/// account counts until the next read, which finds what it was spent on.
fn store_units(conn: &mut PgConnection, account_id: Uuid, read: Priced) -> Result<(), ApiError> {
    let today = Utc::now().date_naive();
    let valued = unit_value::load_account_conn(conn, account_id, Prices::Latest)?
        .filter(ValuedAccount::is_units);
    let (period_id, kind) = match &valued {
        Some(valued) => (valued.current_period().id, HoldingChangeKind::Correction),
        None => {
            let period = NewValuePeriod {
                account_id,
                method: ValueMethod::Units,
                starts_on: today,
                opening_balance: BigDecimal::zero(),
            };
            let period = holding::insert_period_conn(conn, period)?;
            (period.id, HoldingChangeKind::Start)
        }
    };
    let change = |conn: &mut PgConnection, holding_id, kind, units, cash_amount| {
        holding::insert_change_conn(
            conn,
            NewHoldingChange {
                period_id,
                holding_id,
                day: today,
                kind,
                units,
                cash_amount,
                note: Some(NOTE.to_string()),
                vest_id: None,
            },
        )
    };

    let mut sold: Vec<&Holding> = valued.iter().flat_map(|v| v.current_holdings()).collect();
    for row in read.held {
        let wanted = &row.instrument;
        let known = sold
            .iter()
            .position(|h| h.symbol == wanted.symbol && h.exchange == wanted.exchange);
        let (id, before) = match (&valued, known) {
            (Some(valued), Some(at)) => {
                let id = sold.swap_remove(at).id;
                holding::set_average_price_conn(conn, id, row.average_price.as_ref())?;
                (id, valued.units(id, None))
            }
            _ => {
                let new = NewHolding {
                    period_id,
                    symbol: wanted.symbol.clone(),
                    exchange: wanted.exchange.clone(),
                    name: wanted.name.clone(),
                    kind: wanted.kind,
                    currency: wanted.currency,
                    quoted_in_pence: false,
                    rate: read.rate.clone(),
                    rate_day: today,
                    average_price: row.average_price,
                };
                (
                    holding::insert_holding_conn(conn, new)?.id,
                    BigDecimal::zero(),
                )
            }
        };
        let difference = row.units - before;
        if !difference.is_zero() {
            change(conn, Some(id), kind, difference, BigDecimal::zero())?;
        }
    }
    if let Some(valued) = &valued {
        for gone in sold {
            let units = valued.units(gone.id, None);
            if !units.is_zero() {
                change(conn, Some(gone.id), kind, -units, BigDecimal::zero())?;
            }
        }
        let cash = valued.cash(None);
        if !cash.is_zero() {
            change(
                conn,
                None,
                HoldingChangeKind::Cash,
                BigDecimal::zero(),
                -cash,
            )?;
        }
    }
    Ok(())
}
