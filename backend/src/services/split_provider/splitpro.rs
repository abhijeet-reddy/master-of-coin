use std::collections::HashMap;
use std::str::FromStr;

use async_trait::async_trait;
use bigdecimal::BigDecimal;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

use crate::types::SplitProviderType;

use super::superjson;
use super::{
    CreateExternalExpense, CreateExternalGroup, CurrencyAmount, ExpensePage, ExpenseUser,
    ExternalExpenseDetail, ExternalExpenseResult, ExternalExpenseUser, ExternalGroup,
    SharedExpense, SplitProvider, SplitProviderError, UpdateExternalExpense,
};

/// SplitPro API provider implementation.
///
/// Communicates with a self-hosted SplitPro instance via raw HTTP calls
/// to its tRPC endpoints. Authentication uses a long-lived NextAuth session
/// token stored as a cookie.
///
/// SplitPro uses tRPC with SuperJSON transformer, so all requests must be
/// SuperJSON-encoded and responses must be SuperJSON-decoded.
pub struct SplitProProvider {
    http_client: Client,
}

impl SplitProProvider {
    /// Create a SplitPro provider that sends its requests through `http_client`
    pub fn new(http_client: Client) -> Self {
        Self { http_client }
    }

    /// Extract base URL from credentials
    pub(super) fn get_base_url(credentials: &Value) -> Result<String, SplitProviderError> {
        credentials
            .get("base_url")
            .and_then(|v| v.as_str())
            .map(|s| s.trim_end_matches('/').to_string())
            .ok_or_else(|| {
                SplitProviderError::ConfigurationError(
                    "Missing base_url in credentials".to_string(),
                )
            })
    }

    /// Extract session token from credentials
    fn get_session_token(credentials: &Value) -> Result<String, SplitProviderError> {
        credentials
            .get("session_token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                SplitProviderError::ConfigurationError(
                    "Missing session_token in credentials".to_string(),
                )
            })
    }

    /// Extract SplitPro user ID from credentials
    fn get_splitpro_user_id(credentials: &Value) -> Result<i64, SplitProviderError> {
        credentials
            .get("splitpro_user_id")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| {
                SplitProviderError::ConfigurationError(
                    "Missing splitpro_user_id in credentials".to_string(),
                )
            })
    }

    /// Build the web link to an expense
    pub(super) fn expense_url(base_url: &str, expense_id: &str) -> String {
        format!("{}/expenses/{}", base_url, expense_id)
    }

    /// Build a tRPC endpoint URL
    fn build_trpc_url(base_url: &str, procedure: &str) -> String {
        format!("{}/api/trpc/{}", base_url, procedure)
    }

    /// Build the Cookie header value for NextAuth session authentication.
    ///
    /// NextAuth uses `__Secure-next-auth.session-token` when `NEXTAUTH_URL` is HTTPS,
    /// and `next-auth.session-token` when it's HTTP. Since we don't know SplitPro's
    /// `NEXTAUTH_URL` configuration, we send both cookie names so it works either way.
    fn build_session_cookie(session_token: &str) -> String {
        format!(
            "next-auth.session-token={}; __Secure-next-auth.session-token={}",
            session_token, session_token
        )
    }

    /// Make a tRPC mutation request (POST)
    async fn make_mutation_request(
        &self,
        base_url: &str,
        session_token: &str,
        procedure: &str,
        body: Value,
    ) -> Result<Value, SplitProviderError> {
        let url = Self::build_trpc_url(base_url, procedure);

        let response = self
            .http_client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Cookie", Self::build_session_cookie(session_token))
            .json(&body)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body_text = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_http_error(status, &body_text));
        }

        let json_response: Value = serde_json::from_str(&body_text)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        // Check for tRPC-level errors
        if let Some((code, message)) = superjson::decode_error(&json_response) {
            return Err(Self::map_trpc_error(&code, &message));
        }

        Ok(json_response)
    }

    /// Make a tRPC query request (GET)
    async fn make_query_request(
        &self,
        base_url: &str,
        session_token: &str,
        procedure: &str,
        input: &Value,
        bigint_paths: &[&str],
    ) -> Result<Value, SplitProviderError> {
        let encoded_input = superjson::encode_query_input(input, bigint_paths);
        let url = format!(
            "{}?input={}",
            Self::build_trpc_url(base_url, procedure),
            encoded_input
        );

        tracing::debug!(
            "SplitPro query request: {} with cookie: next-auth.session-token={}...{}",
            url,
            &session_token[..std::cmp::min(8, session_token.len())],
            if session_token.len() > 8 {
                "(truncated)"
            } else {
                ""
            }
        );

        let response = self
            .http_client
            .get(&url)
            .header("Cookie", Self::build_session_cookie(session_token))
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body_text = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        // `{:.500}` keeps the first 500 characters. Slicing the reply by bytes instead panics
        // when the cut lands inside an accent or emoji (#312).
        tracing::debug!(
            "SplitPro query response for {}: status={}, body={:.500}",
            procedure,
            status,
            body_text
        );

        if !status.is_success() {
            tracing::warn!(
                "SplitPro query {} failed: HTTP {} - {:.200}",
                procedure,
                status,
                body_text
            );
            return Err(Self::map_http_error(status, &body_text));
        }

        let json_response: Value = serde_json::from_str(&body_text)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        // Check for tRPC-level errors
        if let Some((code, message)) = superjson::decode_error(&json_response) {
            return Err(Self::map_trpc_error(&code, &message));
        }

        Ok(json_response)
    }

    /// Map HTTP status code to SplitProviderError
    fn map_http_error(status: StatusCode, body: &str) -> SplitProviderError {
        match status {
            StatusCode::UNAUTHORIZED => SplitProviderError::AuthenticationFailed(body.to_string()),
            StatusCode::NOT_FOUND => SplitProviderError::NotFound(body.to_string()),
            StatusCode::TOO_MANY_REQUESTS => SplitProviderError::RateLimited(None),
            _ => SplitProviderError::ApiError(format!("HTTP {}: {}", status, body)),
        }
    }

    /// Map tRPC error code to SplitProviderError
    fn map_trpc_error(code: &str, message: &str) -> SplitProviderError {
        match code {
            "UNAUTHORIZED" => SplitProviderError::AuthenticationFailed(message.to_string()),
            "NOT_FOUND" => SplitProviderError::NotFound(message.to_string()),
            "FORBIDDEN" => SplitProviderError::AuthenticationFailed(message.to_string()),
            "TOO_MANY_REQUESTS" => SplitProviderError::RateLimited(None),
            _ => SplitProviderError::ApiError(format!("tRPC {}: {}", code, message)),
        }
    }

    /// Refuse a bill that several people paid for (#252).
    ///
    /// SplitPro stores a single `paidBy`, so sending one payer would quietly credit that
    /// person with the whole bill. Several people paying one person back does fit: see
    /// [`Self::paid_back_user`].
    fn refuse_several_payers(users: &[ExpenseUser]) -> Result<(), SplitProviderError> {
        let payers = users.iter().filter(|user| Self::paid(user)).count();
        if payers > 1 && Self::paid_back_user(users).is_none() {
            return Err(SplitProviderError::NotSupported(format!(
                "SplitPro allows one payer per expense, but {} people paid for this one",
                payers
            )));
        }
        Ok(())
    }

    fn paid(user: &ExpenseUser) -> bool {
        user.paid_share.parse::<f64>().is_ok_and(|paid| paid > 0.0)
    }

    fn owes(user: &ExpenseUser) -> bool {
        user.owed_share.parse::<f64>().is_ok_and(|owed| owed > 0.0)
    }

    /// The one person several others paid back, each their own part (#370).
    ///
    /// SplitPro holds that as money this person received: they are its `paidBy` and the
    /// amount is negative. `None` when fewer than two people paid, or when a payer also owes
    /// a share.
    fn paid_back_user(users: &[ExpenseUser]) -> Option<&ExpenseUser> {
        if users.iter().filter(|user| Self::paid(user)).count() < 2 {
            return None;
        }
        let mut owing = users.iter().filter(|user| Self::owes(user));
        let user = owing.next()?;
        (owing.next().is_none() && !Self::paid(user)).then_some(user)
    }

    /// The `paidBy` and the signed `amount` of an expense, in cents.
    fn payer_and_amount(
        users: &[ExpenseUser],
        cost: &str,
        default_user_id: i64,
    ) -> Result<(i64, i64), SplitProviderError> {
        let cost = superjson::amount_to_bigint(cost).map_err(|e| {
            SplitProviderError::ApiError(format!("Failed to convert amount: {}", e))
        })?;
        let received_by = Self::paid_back_user(users);
        let amount = if received_by.is_some() { -cost } else { cost };
        let paid_by = received_by
            .or_else(|| users.iter().find(|user| Self::paid(user)))
            .and_then(|user| user.external_user_id.parse().ok())
            .unwrap_or(default_user_id);
        Ok((paid_by, amount))
    }

    /// Build the participants array for SplitPro from expense users.
    ///
    /// SplitPro participants have `userId` (number) and `amount` (BigInt).
    /// The amount represents the signed share:
    /// - Positive = person gets money back (payer's net receivable)
    /// - Negative = person owes money
    ///
    /// For a $120 expense where You paid, split equally:
    /// - You: +6000 (you get $60 back)
    /// - Arpit: -6000 (Arpit owes $60)
    fn build_participants(
        users: &[ExpenseUser],
    ) -> Result<(Vec<Value>, Vec<String>), SplitProviderError> {
        let mut participants = Vec::new();
        let mut bigint_paths = Vec::new();

        for (i, user) in users.iter().enumerate() {
            let user_id: i64 = user.external_user_id.parse().map_err(|_| {
                SplitProviderError::ConfigurationError(format!(
                    "Invalid SplitPro user ID: {}",
                    user.external_user_id
                ))
            })?;

            let paid_bigint = superjson::amount_to_bigint(&user.paid_share).map_err(|e| {
                SplitProviderError::ApiError(format!("Failed to convert paid_share: {}", e))
            })?;

            let owed_bigint = superjson::amount_to_bigint(&user.owed_share).map_err(|e| {
                SplitProviderError::ApiError(format!("Failed to convert owed_share: {}", e))
            })?;

            // SplitPro amount = paid_share - owed_share
            // Payer: paid 1200, owes 600 → amount = +600 (gets 600 back)
            // Non-payer: paid 0, owes 600 → amount = -600 (owes 600)
            let amount = paid_bigint - owed_bigint;

            participants.push(json!({
                "userId": user_id,
                "amount": amount.to_string()
            }));

            bigint_paths.push(format!("participants.{}.amount", i));
        }

        Ok((participants, bigint_paths))
    }

    /// Parse an expense from SplitPro's response format into ExternalExpenseDetail.
    fn parse_expense(expense: &Value) -> Option<ExternalExpenseDetail> {
        let id = expense.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id.is_empty() {
            return None;
        }

        // Check if deleted
        if expense.get("deletedAt").is_some()
            && !expense["deletedAt"].is_null()
            && expense.get("deletedBy").is_some()
            && !expense["deletedBy"].is_null()
        {
            return None;
        }

        let name = expense
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Amount is BigInt - comes as a number or string from SuperJSON
        let amount_bigint = expense
            .get("amount")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .unwrap_or(0);
        let paid_by = expense.get("paidBy").and_then(|v| v.as_i64()).unwrap_or(0);

        let currency = expense
            .get("currency")
            .and_then(|v| v.as_str())
            .unwrap_or("USD")
            .to_string();

        let date = expense
            .get("expenseDate")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Parse participants
        let users: Vec<ExternalExpenseUser> = expense
            .get("expenseParticipants")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        let user_id = p.get("userId").and_then(|v| v.as_i64())?;

                        let amount = p
                            .get("amount")
                            .and_then(|v| {
                                v.as_i64()
                                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
                            })
                            .unwrap_or(0);

                        // Get user details if available (from included user relation)
                        let (first_name, last_name) = if let Some(user) = p.get("user") {
                            (
                                user.get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                String::new(),
                            )
                        } else {
                            (String::new(), String::new())
                        };

                        // Determine paid_share vs owed_share from SplitPro's signed amount.
                        // SplitPro amount: positive = gets money back, negative = owes money
                        // For payer who paid 1200, split 600/600: amount = +600 (gets 600 back)
                        // For non-payer: amount = -600 (owes 600)
                        //
                        // Convert to Splitwise format:
                        // paid_share = how much they actually paid (total for payer, 0 for others)
                        // owed_share = their share of the expense
                        //   For payer: owed_share = total - amount (1200 - 600 = 600)
                        //   For non-payer: owed_share = abs(amount) (600)
                        //
                        // A negative expense is money `paidBy` received, so everyone else
                        // paid them back their amount (#370).
                        let (paid_share, owed_share) = if amount_bigint < 0 {
                            let share = superjson::bigint_to_amount(amount.abs());
                            if user_id == paid_by {
                                ("0.00".to_string(), share)
                            } else {
                                (share, "0.00".to_string())
                            }
                        } else if user_id == paid_by {
                            // Payer: paid the full amount, owes (total - amount_received)
                            let owed = amount_bigint - amount; // 1200 - 600 = 600
                            (
                                superjson::bigint_to_amount(amount_bigint),
                                superjson::bigint_to_amount(owed),
                            )
                        } else {
                            // Non-payer: paid nothing, owes abs(amount)
                            (
                                "0.00".to_string(),
                                superjson::bigint_to_amount(amount.abs()),
                            )
                        };

                        Some(ExternalExpenseUser {
                            external_user_id: user_id.to_string(),
                            first_name,
                            last_name,
                            paid_share,
                            owed_share,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Of money received, only what the others get is between people. The receiver's own
        // part of it is left out, as it is of a repayment here (#363).
        let cost = users
            .iter()
            .find(|user| amount_bigint < 0 && user.external_user_id == paid_by.to_string())
            .map(|user| user.owed_share.clone())
            .unwrap_or_else(|| superjson::bigint_to_amount(amount_bigint.abs()));

        Some(ExternalExpenseDetail {
            external_expense_id: id.to_string(),
            description: name,
            cost,
            currency_code: currency,
            date,
            users,
            provider_type: SplitProviderType::SplitPro,
        })
    }

    /// Whether everyone on the expense is listed: then the shares add up to its cost.
    fn has_everyone(expense: &ExternalExpenseDetail) -> bool {
        let total = |share: fn(&ExternalExpenseUser) -> &str| -> Option<i64> {
            expense
                .users
                .iter()
                .map(|user| superjson::amount_to_bigint(share(user)).ok())
                .sum()
        };
        let cost = superjson::amount_to_bigint(&expense.cost).ok();
        total(|user| &user.paid_share) == cost && total(|user| &user.owed_share) == cost
    }

    /// Add the people of `listing` that `expense`, another listing of it, leaves out.
    fn add_people(expense: &mut ExternalExpenseDetail, listing: ExternalExpenseDetail) {
        for user in listing.users {
            let is_listed = expense
                .users
                .iter()
                .any(|listed| listed.external_user_id == user.external_user_id);
            if !is_listed {
                expense.users.push(user);
            }
        }
    }

    /// Call a query procedure and return its decoded answer.
    async fn query(
        &self,
        credentials: &Value,
        procedure: &str,
        input: Value,
    ) -> Result<Value, SplitProviderError> {
        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;
        let response = self
            .make_query_request(&base_url, &session_token, procedure, &input, &[])
            .await?;
        superjson::decode_response(&response).ok_or_else(|| {
            SplitProviderError::InvalidResponse(format!("Failed to decode {procedure}"))
        })
    }

    /// Like [`Self::query`], for an answer that is a list.
    async fn query_list(
        &self,
        credentials: &Value,
        procedure: &str,
        input: Value,
    ) -> Result<Vec<Value>, SplitProviderError> {
        match self.query(credentials, procedure, input).await? {
            Value::Array(items) => Ok(items),
            _ => Err(SplitProviderError::InvalidResponse(format!(
                "Expected {procedure} to answer with a list"
            ))),
        }
    }

    /// Every expense between the user and this friend, newest first.
    ///
    /// SplitPro 2.2 answers with pages, `{ items, nextCursor }`, and older ones with the whole
    /// list. Any other answer is an error: read as "no expenses", it made a sync create an
    /// expense that was already there (#392).
    async fn expenses_with_friend(
        &self,
        credentials: &Value,
        friend_id: i64,
    ) -> Result<Vec<Value>, SplitProviderError> {
        const PROCEDURE: &str = "expense.getExpensesWithFriend";
        let invalid =
            |what: &str| SplitProviderError::InvalidResponse(format!("{PROCEDURE} {what}"));

        let mut expenses = Vec::new();
        let mut input = json!({ "friendId": friend_id });
        loop {
            let mut page = match self.query(credentials, PROCEDURE, input.clone()).await? {
                Value::Array(all) => return Ok(all),
                Value::Object(page) => page,
                _ => Default::default(),
            };
            let Some(Value::Array(items)) = page.remove("items") else {
                return Err(invalid(
                    "answered with neither a list nor a page of expenses",
                ));
            };
            expenses.extend(items);

            let next = match page.remove("nextCursor") {
                None | Some(Value::Null) => return Ok(expenses),
                Some(next) => next,
            };
            if input["cursor"] == next {
                return Err(invalid("sent the same page twice"));
            }
            input["cursor"] = next;
        }
    }

    fn parse_friend_id(friend_id: &str) -> Result<i64, SplitProviderError> {
        friend_id.parse().map_err(|_| {
            SplitProviderError::ConfigurationError("Invalid friend_id format".to_string())
        })
    }

    /// An amount in cents, which arrives as a number or as text.
    fn cents(value: Option<&Value>) -> Option<BigDecimal> {
        let cents = value.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))?;
        BigDecimal::from_str(&superjson::bigint_to_amount(cents)).ok()
    }

    /// What an expense changed between the user and a friend; `None` when it was deleted.
    ///
    /// A participant's amount is what they get back, so the payer's is positive and the
    /// others' are negative. Only the payer is owed anything.
    fn shared_expense(
        expense: &Value,
        user_id: i64,
        friend_id: i64,
    ) -> Result<Option<SharedExpense>, SplitProviderError> {
        if !expense["deletedBy"].is_null() || !expense["deletedAt"].is_null() {
            return Ok(None);
        }
        let text = |key: &str| expense[key].as_str().map(str::to_string);
        let invalid = |what: &str| {
            SplitProviderError::InvalidResponse(format!("SplitPro sent an expense with no {what}"))
        };
        let amount_of = |id: i64| {
            let participant = expense["expenseParticipants"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["userId"].as_i64() == Some(id));
            match participant {
                Some(p) => Self::cents(p.get("amount")).ok_or_else(|| invalid("share")),
                None => Ok(BigDecimal::from(0)),
            }
        };
        let paid_by = expense["paidBy"].as_i64().ok_or_else(|| invalid("payer"))?;
        let amount = if paid_by == user_id {
            -amount_of(friend_id)?
        } else if paid_by == friend_id {
            amount_of(user_id)?
        } else {
            BigDecimal::from(0)
        };
        Ok(Some(SharedExpense {
            external_expense_id: text("id").ok_or_else(|| invalid("id"))?,
            description: text("name").unwrap_or_default(),
            date: text("expenseDate").unwrap_or_default(),
            currency_code: text("currency").ok_or_else(|| invalid("currency"))?,
            amount,
        }))
    }

    /// Fetch all friend IDs from SplitPro's `user.getFriends` tRPC endpoint.
    ///
    /// Used when `get_expenses()` is called without a specific `friend_id` so
    /// we can iterate over every friend and merge their expenses.
    async fn fetch_friend_ids(
        &self,
        base_url: &str,
        session_token: &str,
    ) -> Result<Vec<i64>, SplitProviderError> {
        let input = json!({});

        let response = self
            .make_query_request(base_url, session_token, "user.getFriends", &input, &[])
            .await?;

        let data = superjson::decode_response(&response).ok_or_else(|| {
            SplitProviderError::InvalidResponse("Failed to decode getFriends response".to_string())
        })?;

        let friends_array = data.as_array().ok_or_else(|| {
            SplitProviderError::InvalidResponse("Expected array of friends".to_string())
        })?;

        let ids: Vec<i64> = friends_array
            .iter()
            .filter_map(|f| f.get("id").and_then(|v| v.as_i64()))
            .collect();

        tracing::info!("SplitPro: discovered {} friends", ids.len());

        Ok(ids)
    }
}

#[async_trait]
impl SplitProvider for SplitProProvider {
    fn provider_type(&self) -> SplitProviderType {
        SplitProviderType::SplitPro
    }

    async fn create_expense(
        &self,
        credentials: &Value,
        request: CreateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        self.check_supported(&request)?;

        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;
        let splitpro_user_id = Self::get_splitpro_user_id(credentials)?;

        // Build participants
        let (participants, participant_bigint_paths) = Self::build_participants(&request.users)?;

        let (paid_by, amount_bigint) =
            Self::payer_and_amount(&request.users, &request.cost, splitpro_user_id)?;

        // Build the expense data.
        //
        // `groupId` was hardcoded `null` here. It is now threaded from the request so
        // a mapped split group reaches SplitPro, and so an ungrouped transaction keeps
        // sending `null` exactly as before.
        let expense_data = json!({
            "paidBy": paid_by,
            "name": request.description,
            "category": "general",
            "amount": amount_bigint.to_string(),
            "groupId": request.group_id,
            "splitType": "EXACT",
            "currency": request.currency_code,
            "participants": participants,
            "expenseDate": request.date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
        });

        // Build BigInt paths
        let mut bigint_paths: Vec<&str> = vec!["amount"];
        let path_strings: Vec<String> = participant_bigint_paths;
        let path_refs: Vec<&str> = path_strings.iter().map(|s| s.as_str()).collect();
        bigint_paths.extend(path_refs);

        // Date paths for SuperJSON encoding
        let date_paths: Vec<&str> = vec!["expenseDate"];

        let body =
            superjson::encode_mutation_body_with_dates(&expense_data, &bigint_paths, &date_paths);

        // Make the tRPC call
        let response = self
            .make_mutation_request(&base_url, &session_token, "expense.addOrEditExpense", body)
            .await?;

        // Parse response - SplitPro returns the created expense(s)
        let data = superjson::decode_response(&response).ok_or_else(|| {
            SplitProviderError::InvalidResponse("Failed to decode tRPC response".to_string())
        })?;

        // Response is an array of expenses (since addOrEditExpense accepts arrays)
        let expense_id = if let Some(arr) = data.as_array() {
            arr.first()
                .and_then(|exp| exp.get("id"))
                .and_then(|id| id.as_str())
                .unwrap_or("")
                .to_string()
        } else {
            data.get("id")
                .and_then(|id| id.as_str())
                .unwrap_or("")
                .to_string()
        };

        if expense_id.is_empty() {
            return Err(SplitProviderError::InvalidResponse(
                "No expense ID in response".to_string(),
            ));
        }

        Ok(ExternalExpenseResult {
            external_expense_id: expense_id.clone(),
            external_url: Some(Self::expense_url(&base_url, &expense_id)),
        })
    }

    async fn update_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        if let Some(users) = &request.users {
            Self::refuse_several_payers(users)?;
        }

        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;
        let splitpro_user_id = Self::get_splitpro_user_id(credentials)?;

        // First, fetch the existing expense to get current values
        let existing = self
            .get_expense_by_id(credentials, external_expense_id)
            .await?
            .ok_or_else(|| {
                SplitProviderError::NotFound(format!("Expense {} not found", external_expense_id))
            })?;

        // Build updated expense data, merging with existing
        let description = request.description.unwrap_or(existing.description);
        let cost = request.cost.unwrap_or(existing.cost);
        let currency_code = request.currency_code.unwrap_or(existing.currency_code);

        // Without new shares the existing ones are sent back as they are
        let users = request.users.unwrap_or_else(|| {
            existing
                .users
                .into_iter()
                .map(|user| ExpenseUser {
                    external_user_id: user.external_user_id,
                    paid_share: user.paid_share,
                    owed_share: user.owed_share,
                })
                .collect()
        });
        let (participants, participant_bigint_paths) = Self::build_participants(&users)?;
        let (paid_by, amount_bigint) = Self::payer_and_amount(&users, &cost, splitpro_user_id)?;

        let date = request
            .date
            .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
            .unwrap_or(existing.date);

        // `groupId` was hardcoded `null` here too, which moved a grouped expense OUT
        // of its group on every edit. Since the update path re-pushes unconditionally
        // (`handlers/transactions.rs:112`), that was one PUT away from un-grouping
        // every grouped expense. It is now threaded from the request.
        //
        // `remove_from_group` (#111) needs nothing here: this mutation replaces the whole
        // expense, so an ungrouped edit already sends `groupId: null`.
        let expense_data = json!({
            "expenseId": external_expense_id,
            "paidBy": paid_by,
            "name": description,
            "category": "general",
            "amount": amount_bigint.to_string(),
            "groupId": request.group_id,
            "splitType": "EXACT",
            "currency": currency_code,
            "participants": participants,
            "expenseDate": date
        });

        // Build BigInt paths
        let mut bigint_paths: Vec<&str> = vec!["amount"];
        let path_strings: Vec<String> = participant_bigint_paths;
        let path_refs: Vec<&str> = path_strings.iter().map(|s| s.as_str()).collect();
        bigint_paths.extend(path_refs);

        // Date paths for SuperJSON encoding
        let date_paths: Vec<&str> = vec!["expenseDate"];

        let body =
            superjson::encode_mutation_body_with_dates(&expense_data, &bigint_paths, &date_paths);

        // Make the tRPC call (same endpoint for create and edit)
        self.make_mutation_request(&base_url, &session_token, "expense.addOrEditExpense", body)
            .await?;

        Ok(ExternalExpenseResult {
            external_expense_id: external_expense_id.to_string(),
            external_url: Some(Self::expense_url(&base_url, external_expense_id)),
        })
    }

    async fn delete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;

        let delete_data = json!({
            "expenseId": external_expense_id
        });

        let body = superjson::encode_mutation_body(&delete_data, &[]);

        self.make_mutation_request(&base_url, &session_token, "expense.deleteExpense", body)
            .await?;

        Ok(())
    }

    fn check_supported(&self, request: &CreateExternalExpense) -> Result<(), SplitProviderError> {
        Self::refuse_several_payers(&request.users)
    }

    fn can_undelete(&self) -> bool {
        false
    }

    /// SplitPro's expense router has `deleteExpense` and no undelete procedure, so a
    /// restore creates a new expense instead (see `SplitSyncService`). Its own delete
    /// is a soft delete in its database; reaching into that database is not an option.
    async fn undelete_expense(
        &self,
        _credentials: &Value,
        _external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        Err(SplitProviderError::NotSupported(
            "SplitPro has no undelete; a restore creates a new expense".to_string(),
        ))
    }

    async fn get_expenses(
        &self,
        credentials: &Value,
        friend_id: Option<&str>,
        dated_after: Option<&str>,
        dated_before: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<ExpensePage, SplitProviderError> {
        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;

        // Build the list of friend IDs to query.
        //
        // SplitPro's API only supports `getExpensesWithFriend` (one friend at
        // a time).  When a specific friend_id is provided we use it directly.
        // When `None` is passed (e.g. drift detection fetching *all* expenses)
        // we first call `user.getFriends` to discover every friend and then
        // query each one, deduplicating by expense ID.
        //
        // The answer names only the user and that friend, whoever else is on the expense, so
        // the listings of one expense are put together.
        let friend_ids: Vec<i64> = if let Some(fid) = friend_id {
            let parsed: i64 = fid.parse().map_err(|_| {
                SplitProviderError::ConfigurationError("Invalid friend_id format".to_string())
            })?;
            vec![parsed]
        } else {
            self.fetch_friend_ids(&base_url, &session_token).await?
        };

        if friend_ids.is_empty() {
            tracing::info!("SplitPro: no friends found, returning empty expense list");
            return Ok(ExpensePage::default());
        }

        let mut all_expenses: Vec<ExternalExpenseDetail> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();

        for fid in &friend_ids {
            let listing = self.expenses_with_friend(credentials, *fid).await?;
            for expense in listing.iter().filter_map(Self::parse_expense) {
                match positions.get(&expense.external_expense_id) {
                    Some(&position) => Self::add_people(&mut all_expenses[position], expense),
                    None => {
                        positions.insert(expense.external_expense_id.clone(), all_expenses.len());
                        all_expenses.push(expense);
                    }
                }
            }
        }

        // Apply date filtering client-side
        if let Some(after) = dated_after {
            all_expenses.retain(|e| e.date.as_str() >= after);
        }
        if let Some(before) = dated_before {
            all_expenses.retain(|e| e.date.as_str() <= before);
        }

        // Everything was read above, so the page is cut here
        let mut page = ExpensePage::cut_from(all_expenses, limit, offset);

        // Someone who isn't in any listing read above is only named by the expense itself
        let mut expenses = Vec::with_capacity(page.expenses.len());
        for expense in page.expenses {
            if Self::has_everyone(&expense) {
                expenses.push(expense);
            } else {
                let id = &expense.external_expense_id;
                expenses.extend(self.get_expense_by_id(credentials, id).await?);
            }
        }
        page.expenses = expenses;
        Ok(page)
    }

    async fn get_expense_by_id(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;

        let input = json!({ "expenseId": external_expense_id });

        let response = self
            .make_query_request(
                &base_url,
                &session_token,
                "expense.getExpenseDetails",
                &input,
                &[],
            )
            .await;

        match response {
            Ok(resp) => {
                let data = superjson::decode_response(&resp);
                match data {
                    Some(expense_data) if !expense_data.is_null() => {
                        Ok(Self::parse_expense(&expense_data))
                    }
                    _ => Ok(None),
                }
            }
            Err(SplitProviderError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// SplitPro group listing is not implemented.
    ///
    /// SplitPro's `expense.addOrEditExpense` mutation does accept a `groupId`, and
    /// this client now forwards one, so a mapping stored against a SplitPro provider
    /// WILL be sent. What is missing is discovery: no group-listing tRPC procedure is
    /// called anywhere in this client, and none could be verified without calling a
    /// live instance. So the owner cannot pick a SplitPro mapping from a list, and the
    /// pre-push membership check has nothing to validate against.
    ///
    /// Returning `NotSupported` makes that explicit instead of presenting an empty
    /// list, which would read as "this provider has no groups" and would let a push
    /// skip validation silently. If a procedure turns up, this is the only place that
    /// changes.
    async fn get_groups(
        &self,
        _credentials: &Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError> {
        Err(SplitProviderError::NotSupported(
            "SplitPro group listing is not implemented".to_string(),
        ))
    }

    async fn get_friend_balances(
        &self,
        credentials: &Value,
        friend_ids: &[String],
    ) -> Result<HashMap<String, Vec<CurrencyAmount>>, SplitProviderError> {
        let mut listed: Option<Vec<i64>> = None;
        let mut balances = HashMap::new();
        for friend_id in friend_ids {
            let Ok(id) = Self::parse_friend_id(friend_id) else {
                continue;
            };
            let rows = self
                .query_list(
                    credentials,
                    "user.getBalancesWithFriend",
                    json!({ "friendId": id }),
                )
                .await?;
            // SplitPro answers with nothing both for a settled friend and for an id it
            // doesn't know, so only someone on the friends list counts as settled.
            if rows.is_empty() {
                if listed.is_none() {
                    let base_url = Self::get_base_url(credentials)?;
                    let session_token = Self::get_session_token(credentials)?;
                    listed = Some(self.fetch_friend_ids(&base_url, &session_token).await?);
                }
                if !listed.as_ref().is_some_and(|ids| ids.contains(&id)) {
                    continue;
                }
            }
            // One row per currency and group.
            let mut amounts: Vec<CurrencyAmount> = Vec::new();
            for row in &rows {
                let (Some(currency), Some(amount)) =
                    (row["currency"].as_str(), Self::cents(row.get("amount")))
                else {
                    return Err(SplitProviderError::InvalidResponse(
                        "SplitPro sent a balance with no currency or amount".to_string(),
                    ));
                };
                match amounts.iter_mut().find(|a| a.currency_code == currency) {
                    Some(total) => total.amount += amount,
                    None => amounts.push(CurrencyAmount {
                        currency_code: currency.to_string(),
                        amount,
                    }),
                }
            }
            balances.insert(friend_id.clone(), amounts);
        }
        Ok(balances)
    }

    async fn get_shared_expenses(
        &self,
        credentials: &Value,
        friend_id: &str,
    ) -> Result<Vec<SharedExpense>, SplitProviderError> {
        let user_id = Self::get_splitpro_user_id(credentials)?;
        let friend_id = Self::parse_friend_id(friend_id)?;
        self.expenses_with_friend(credentials, friend_id)
            .await?
            .iter()
            .filter_map(|expense| Self::shared_expense(expense, user_id, friend_id).transpose())
            .collect()
    }

    async fn get_shared_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        friend_id: &str,
    ) -> Result<Option<SharedExpense>, SplitProviderError> {
        let user_id = Self::get_splitpro_user_id(credentials)?;
        let friend_id = Self::parse_friend_id(friend_id)?;
        let input = json!({ "expenseId": external_expense_id });
        match self
            .query(credentials, "expense.getExpenseDetails", input)
            .await
        {
            Ok(Value::Null) | Err(SplitProviderError::NotFound(_)) => Ok(None),
            Ok(expense) => Self::shared_expense(&expense, user_id, friend_id),
            Err(e) => Err(e),
        }
    }

    /// Not implemented: a created group could not be checked or linked without a listing.
    async fn create_group(
        &self,
        _credentials: &Value,
        _request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError> {
        Err(SplitProviderError::NotSupported(
            "SplitPro group creation is not implemented".to_string(),
        ))
    }

    async fn validate_credentials(&self, credentials: &Value) -> Result<bool, SplitProviderError> {
        let base_url = Self::get_base_url(credentials)?;
        let session_token = Self::get_session_token(credentials)?;

        tracing::info!(
            "Validating SplitPro credentials: base_url={}, session_token_prefix={}",
            base_url,
            &session_token[..std::cmp::min(12, session_token.len())]
        );

        let input = json!({});

        let result = self
            .make_query_request(&base_url, &session_token, "user.me", &input, &[])
            .await;

        match &result {
            Ok(response) => {
                tracing::info!("SplitPro validate_credentials succeeded: {:?}", response);
            }
            Err(SplitProviderError::AuthenticationFailed(msg)) => {
                tracing::warn!("SplitPro validate_credentials auth failed: {}", msg);
            }
            Err(e) => {
                tracing::error!("SplitPro validate_credentials error: {:?}", e);
            }
        }

        match result {
            Ok(_) => Ok(true),
            Err(SplitProviderError::AuthenticationFailed(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn refresh_credentials(
        &self,
        _credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError> {
        // SplitPro sessions are long-lived and don't need refresh
        Ok(None)
    }
}
