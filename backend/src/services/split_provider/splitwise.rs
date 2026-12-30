use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::services::http_clients::build_client;
use crate::types::SplitProviderType;

use super::balances::{PersonShare, Repayment, owed_between, parse_amount};
use super::{
    CreateExternalExpense, CreateExternalGroup, CurrencyAmount, ExpensePage, ExpenseUser,
    ExternalExpenseDetail, ExternalExpenseResult, ExternalExpenseUser, ExternalGroup,
    ExternalGroupMember, SharedExpense, SplitProvider, SplitProviderError, UpdateExternalExpense,
};

/// Added to the notes (`details`) of every expense MOC creates on Splitwise (#321).
///
/// Never put it in the title: the search for a create whose answer was lost compares
/// titles, and a pulled expense uses the title as the transaction's.
const MOC_MARKER: &str = "Added automatically via MOC (an expense automation tool)";

/// How many expenses to ask for at a time when reading all of them.
const PAGE_SIZE: usize = 200;

/// Splitwise API provider implementation
pub struct SplitwiseProvider {
    http_client: Client,
    base_url: String,
}

impl SplitwiseProvider {
    const BASE_URL: &'static str = "https://secure.splitwise.com/api/v3.0";
    const OAUTH_BASE_URL: &'static str = "https://secure.splitwise.com";

    /// Create a Splitwise provider that sends its requests through `http_client`
    pub fn new(http_client: Client) -> Self {
        Self {
            http_client,
            base_url: Self::BASE_URL.to_string(),
        }
    }

    /// Create a provider that talks to a different API root, so tests can capture
    /// the exact requests sent instead of reaching the real Splitwise API.
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            http_client: build_client(),
            base_url: base_url.into(),
        }
    }

    /// Extract access token from credentials
    fn get_access_token(credentials: &Value) -> Result<String, SplitProviderError> {
        credentials
            .get("access_token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                SplitProviderError::ConfigurationError(
                    "Missing access_token in credentials".to_string(),
                )
            })
    }

    /// Extract refresh token from credentials
    fn get_refresh_token(credentials: &Value) -> Result<String, SplitProviderError> {
        credentials
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                SplitProviderError::ConfigurationError(
                    "Missing refresh_token in credentials".to_string(),
                )
            })
    }

    /// Check if token is expired
    fn is_token_expired(credentials: &Value) -> bool {
        if let Some(expires_at) = credentials.get("token_expires_at").and_then(|v| v.as_str()) {
            if let Ok(expires) = DateTime::parse_from_rfc3339(expires_at) {
                return Utc::now() >= expires.with_timezone(&Utc);
            }
        }
        false
    }

    /// Build flattened users array for Splitwise API
    /// Format: users__0__user_id, users__0__paid_share, users__0__owed_share, etc.
    fn build_users_params(users: &[ExpenseUser]) -> Vec<(String, String)> {
        let mut params = Vec::new();
        for (i, user) in users.iter().enumerate() {
            params.push((
                format!("users__{}__user_id", i),
                user.external_user_id.clone(),
            ));
            params.push((format!("users__{}__paid_share", i), user.paid_share.clone()));
            params.push((format!("users__{}__owed_share", i), user.owed_share.clone()));
        }
        params
    }

    /// Map HTTP status code to SplitProviderError
    fn map_status_error(status: StatusCode, body: &str) -> SplitProviderError {
        match status {
            StatusCode::UNAUTHORIZED => SplitProviderError::AuthenticationFailed(body.to_string()),
            StatusCode::NOT_FOUND => SplitProviderError::NotFound(body.to_string()),
            StatusCode::TOO_MANY_REQUESTS => SplitProviderError::RateLimited(None),
            _ => SplitProviderError::ApiError(format!("HTTP {}: {}", status, body)),
        }
    }
}

impl SplitwiseProvider {
    /// Get one expense as Splitwise sends it, deleted or not. `None` when there is none.
    async fn fetch_expense_json(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<Value>, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let response = self
            .http_client
            .get(format!(
                "{}/get_expense/{}",
                self.base_url, external_expense_id
            ))
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();

        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }

        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        // Splitwise returns { "expense": { ... } } for single expense
        let mut json: Value = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        json.get_mut("expense")
            .map(|expense| Some(expense.take()))
            .ok_or_else(|| {
                SplitProviderError::InvalidResponse("Missing 'expense' field".to_string())
            })
    }

    /// Read something from the API. `None` when Splitwise answers 404 or 403, which is how it
    /// says that this is not there for the user.
    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        credentials: &Value,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<T>, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;
        let response = self
            .http_client
            .get(format!("{}/{}", self.base_url, path))
            .bearer_auth(&access_token)
            .query(query)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN {
            return Ok(None);
        }
        let body = response
            .text()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;
        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }
        serde_json::from_str(&body)
            .map(Some)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))
    }

    fn get_user_id(credentials: &Value) -> Result<String, SplitProviderError> {
        crate::services::split_sync_service::extract_external_user_id(credentials).ok_or_else(
            || {
                SplitProviderError::ConfigurationError(
                    "Missing splitwise_user_id in credentials".to_string(),
                )
            },
        )
    }

    /// Whether the expense's notes on Splitwise carry MOC's marker now. An expense that
    /// is gone has none; the update that follows reports that itself.
    async fn has_moc_marker(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<bool, SplitProviderError> {
        let expense = self
            .fetch_expense_json(credentials, external_expense_id)
            .await?;
        Ok(expense
            .as_ref()
            .and_then(|expense| expense.get("details"))
            .and_then(|details| details.as_str())
            .is_some_and(|details| details.contains(MOC_MARKER)))
    }

    /// Get one expense. Splitwise also answers for deleted ones, so `deleted` says which
    /// kind is wanted; the other kind is `None`.
    async fn fetch_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        deleted: bool,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        let Some(expense_val) = self
            .fetch_expense_json(credentials, external_expense_id)
            .await?
        else {
            return Ok(None);
        };

        let is_deleted = expense_val
            .get("deleted_at")
            .and_then(|v| v.as_str())
            .is_some();
        if is_deleted != deleted {
            return Ok(None);
        }

        let id = expense_val.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let description = expense_val
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cost = expense_val
            .get("cost")
            .and_then(|v| v.as_str())
            .unwrap_or("0.00")
            .to_string();
        let currency_code = expense_val
            .get("currency_code")
            .and_then(|v| v.as_str())
            .unwrap_or("USD")
            .to_string();
        let date = expense_val
            .get("date")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Parse users array
        let users = expense_val
            .get("users")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| {
                        let user_obj = u.get("user")?;
                        Some(ExternalExpenseUser {
                            external_user_id: user_obj
                                .get("id")
                                .and_then(|v| v.as_i64())
                                .map(|id| id.to_string())
                                .unwrap_or_default(),
                            first_name: user_obj
                                .get("first_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            last_name: user_obj
                                .get("last_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            paid_share: u
                                .get("paid_share")
                                .and_then(|v| v.as_str())
                                .unwrap_or("0.00")
                                .to_string(),
                            owed_share: u
                                .get("owed_share")
                                .and_then(|v| v.as_str())
                                .unwrap_or("0.00")
                                .to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(Some(ExternalExpenseDetail {
            external_expense_id: id.to_string(),
            description,
            cost,
            currency_code,
            date,
            users,
            provider_type: SplitProviderType::Splitwise,
        }))
    }
}

#[async_trait]
impl SplitProvider for SplitwiseProvider {
    fn provider_type(&self) -> SplitProviderType {
        SplitProviderType::Splitwise
    }

    async fn create_expense(
        &self,
        credentials: &Value,
        request: CreateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        // Build request body with flattened users format
        let mut params = vec![
            ("cost".to_string(), request.cost),
            ("description".to_string(), request.description),
            ("currency_code".to_string(), request.currency_code),
            // Explicit UTC designator: Splitwise reads a naive datetime in the
            // account's timezone, shifting the expense (#100).
            (
                "date".to_string(),
                request.date.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            ),
        ];

        // Add group_id if provided
        if let Some(group_id) = request.group_id {
            params.push(("group_id".to_string(), group_id.to_string()));
        }

        // Always sent, so friends can tell the expense was not typed in by hand (#321)
        params.push((
            "details".to_string(),
            with_moc_marker(request.notes.as_deref().unwrap_or_default()),
        ));

        // Add flattened users
        params.extend(Self::build_users_params(&request.users));

        // Make API request
        let response = self
            .http_client
            .post(format!("{}/create_expense", self.base_url))
            .bearer_auth(&access_token)
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        // Parse response
        let json_response: SplitwiseExpenseResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        // Check for errors in response
        // Splitwise returns "errors": {} on success, so we need to check for non-empty errors
        check_reported_errors(json_response.errors)?;

        // Extract expense ID from first expense in response
        let expense = json_response
            .expenses
            .and_then(|mut exps| exps.pop())
            .ok_or_else(|| {
                SplitProviderError::InvalidResponse("No expense in response".to_string())
            })?;

        Ok(ExternalExpenseResult {
            external_expense_id: expense.id.to_string(),
            external_url: Some(format!(
                "https://secure.splitwise.com/expenses/{}",
                expense.id
            )),
        })
    }

    async fn update_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let mut params = Vec::new();

        // Add updated fields
        if let Some(description) = request.description {
            params.push(("description".to_string(), description));
        }
        if let Some(cost) = request.cost {
            params.push(("cost".to_string(), cost));
        }
        if let Some(currency_code) = request.currency_code {
            params.push(("currency_code".to_string(), currency_code));
        }
        if let Some(date) = request.date {
            params.push((
                "date".to_string(),
                date.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            ));
        }
        // Add group_id when the transaction belongs to a mapped split group.
        //
        // Omitting the parameter leaves the expense's existing group untouched, which
        // is the correct behaviour for an ungrouped transaction. Sending it keeps a
        // grouped expense in its group across edits. `group_id=0` moves the expense to
        // Splitwise's "non-group expenses", for a group MOC put it in and the owner has
        // since cleared (#111).
        if let Some(group_id) = update_group_param(request.group_id, request.remove_from_group) {
            params.push(("group_id".to_string(), group_id));
        }
        // Sending `details` replaces what is there, so the marker goes back on, but only if
        // the expense had it: one MOC merely linked must not be labelled as MOC's (#321).
        // Without notes nothing is sent, which leaves the marker and any text a friend
        // added alone.
        if let Some(notes) = request.notes {
            let details = if self
                .has_moc_marker(credentials, external_expense_id)
                .await?
            {
                with_moc_marker(&notes)
            } else {
                notes
            };
            params.push(("details".to_string(), details));
        }

        // Add users if provided (replaces all users)
        if let Some(users) = request.users {
            params.extend(Self::build_users_params(&users));
        }

        // Make API request
        let response = self
            .http_client
            .post(format!(
                "{}/update_expense/{}",
                self.base_url, external_expense_id
            ))
            .bearer_auth(&access_token)
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        // Parse response
        let json_response: SplitwiseExpenseResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        // Check for errors (Splitwise returns "errors": {} on success)
        check_reported_errors(json_response.errors)?;

        Ok(ExternalExpenseResult {
            external_expense_id: external_expense_id.to_string(),
            external_url: Some(format!(
                "https://secure.splitwise.com/expenses/{}",
                external_expense_id
            )),
        })
    }

    async fn delete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let response = self
            .http_client
            .post(format!(
                "{}/delete_expense/{}",
                self.base_url, external_expense_id
            ))
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        // Parse response to check for success
        let json_response: SplitwiseDeleteResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        if !json_response.success {
            return Err(SplitProviderError::ApiError(
                "Delete operation failed".to_string(),
            ));
        }

        Ok(())
    }

    /// `POST /undelete_expense/{id}`. Like delete, a 200 is not success on its own:
    /// only `success: true` in the body is.
    async fn undelete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let response = self
            .http_client
            .post(format!(
                "{}/undelete_expense/{}",
                self.base_url, external_expense_id
            ))
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        let json_response: SplitwiseDeleteResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        if !json_response.success {
            return Err(SplitProviderError::ApiError(
                "Undelete operation failed".to_string(),
            ));
        }

        Ok(())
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
        let access_token = Self::get_access_token(credentials)?;

        let mut params: Vec<(&str, String)> = Vec::new();

        if let Some(fid) = friend_id {
            params.push(("friend_id", fid.to_string()));
        }
        if let Some(after) = dated_after {
            params.push(("dated_after", after.to_string()));
        }
        if let Some(before) = dated_before {
            params.push(("dated_before", before.to_string()));
        }
        let lim = limit.unwrap_or(50);
        params.push(("limit", lim.to_string()));
        let offset = offset.unwrap_or(0);
        if offset > 0 {
            params.push(("offset", offset.to_string()));
        }

        let response = self
            .http_client
            .get(format!("{}/get_expenses", self.base_url))
            .bearer_auth(&access_token)
            .query(&params)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        let json_response: SplitwiseGetExpensesResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        let expenses = json_response.expenses.unwrap_or_default();

        // Deleted expenses take up places in the list, and Splitwise may cap the page below
        // what was asked for. So count what it listed, and only an empty page is the end.
        let listed_ids: Vec<String> = expenses.iter().map(|exp| exp.id.to_string()).collect();
        let next_offset = (!listed_ids.is_empty()).then(|| offset + listed_ids.len() as u32);

        let expenses: Vec<ExternalExpenseDetail> = expenses
            .into_iter()
            .filter(|exp| exp.deleted_at.is_none())
            .map(|exp| {
                let users = exp
                    .users
                    .unwrap_or_default()
                    .into_iter()
                    .map(|u| ExternalExpenseUser {
                        external_user_id: u.user.id.to_string(),
                        first_name: u.user.first_name.unwrap_or_default(),
                        last_name: u.user.last_name.unwrap_or_default(),
                        paid_share: u.paid_share.unwrap_or_else(|| "0.00".to_string()),
                        owed_share: u.owed_share.unwrap_or_else(|| "0.00".to_string()),
                    })
                    .collect();

                ExternalExpenseDetail {
                    external_expense_id: exp.id.to_string(),
                    description: exp.description.unwrap_or_default(),
                    cost: exp.cost.unwrap_or_else(|| "0.00".to_string()),
                    currency_code: exp.currency_code.unwrap_or_else(|| "USD".to_string()),
                    date: exp.date.unwrap_or_default(),
                    users,
                    provider_type: SplitProviderType::Splitwise,
                }
            })
            .collect();

        Ok(ExpensePage {
            expenses,
            listed_ids,
            next_offset,
        })
    }

    async fn get_expense_by_id(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        self.fetch_expense(credentials, external_expense_id, false)
            .await
    }

    async fn get_deleted_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        self.fetch_expense(credentials, external_expense_id, true)
            .await
    }

    async fn get_groups(
        &self,
        credentials: &Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let response = self
            .http_client
            .get(format!("{}/get_groups", self.base_url))
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        let json_response: SplitwiseGetGroupsResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        let groups = json_response
            .groups
            .unwrap_or_default()
            .into_iter()
            // Group 0 is Splitwise's "Non-group expenses" bucket, not a real group:
            // its member list is every friend, and mapping onto it would mean
            // "no group" while looking like a mapping. Omitting group_id already
            // expresses that, so never offer it as a choice.
            .filter(|group| group.id != 0)
            .map(ExternalGroup::from)
            .collect();

        Ok(groups)
    }

    async fn get_friend_balances(
        &self,
        credentials: &Value,
        friend_ids: &[String],
    ) -> Result<HashMap<String, Vec<CurrencyAmount>>, SplitProviderError> {
        let listed: SplitwiseFriends = self
            .read(credentials, "get_friends", &[])
            .await?
            .ok_or_else(|| {
                SplitProviderError::ApiError("Splitwise refused to list friends".to_string())
            })?;
        let mut listed: HashMap<String, SplitwiseFriend> = listed
            .friends
            .into_iter()
            .map(|friend| (friend.id.to_string(), friend))
            .collect();

        let mut balances = HashMap::new();
        for friend_id in friend_ids {
            // The list can leave someone out who does have a balance, so ask for them by id.
            let friend = match listed.remove(friend_id) {
                Some(friend) => Some(friend),
                None if friend_id.parse::<i64>().is_ok() => self
                    .read::<SplitwiseOneFriend>(
                        credentials,
                        &format!("get_friend/{friend_id}"),
                        &[],
                    )
                    .await?
                    .map(|answer| answer.friend),
                None => None,
            };
            let Some(balance) = friend.and_then(|friend| friend.balance) else {
                continue;
            };
            let amounts = balance
                .into_iter()
                .map(|b| {
                    Ok(CurrencyAmount {
                        amount: parse_amount(&b.amount)?,
                        currency_code: b.currency_code,
                    })
                })
                .collect::<Result<_, SplitProviderError>>()?;
            balances.insert(friend_id.clone(), amounts);
        }
        Ok(balances)
    }

    async fn get_shared_expenses(
        &self,
        credentials: &Value,
        friend_id: &str,
    ) -> Result<Vec<SharedExpense>, SplitProviderError> {
        let user_id = Self::get_user_id(credentials)?;
        let mut shared = Vec::new();
        let mut seen = HashSet::new();
        let mut offset = 0;
        // Splitwise may cap the page below what was asked for, so a short page is not the
        // end: a page with nothing new on it is.
        loop {
            let query = [
                ("friend_id", friend_id.to_string()),
                ("limit", PAGE_SIZE.to_string()),
                ("offset", offset.to_string()),
            ];
            let page = self
                .read::<SplitwiseGetExpensesResponse>(credentials, "get_expenses", &query)
                .await?
                .and_then(|answer| answer.expenses)
                .unwrap_or_default();
            offset += page.len();
            let seen_before = seen.len();
            for expense in page {
                if seen.insert(expense.id) && expense.deleted_at.is_none() {
                    shared.push(expense.between(&user_id, friend_id)?);
                }
            }
            if seen.len() == seen_before {
                return Ok(shared);
            }
        }
    }

    async fn get_shared_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        friend_id: &str,
    ) -> Result<Option<SharedExpense>, SplitProviderError> {
        let user_id = Self::get_user_id(credentials)?;
        let answer: Option<SplitwiseOneExpense> = self
            .read(
                credentials,
                &format!("get_expense/{external_expense_id}"),
                &[],
            )
            .await?;
        answer
            .map(|answer| answer.expense)
            .filter(|expense| expense.deleted_at.is_none())
            .map(|expense| expense.between(&user_id, friend_id))
            .transpose()
    }

    async fn create_group(
        &self,
        credentials: &Value,
        request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        // Splitwise adds the user itself.
        let mut params = vec![("name".to_string(), request.name)];
        for (i, member) in request.members.into_iter().enumerate() {
            params.push((format!("users__{}__user_id", i), member.external_user_id));
        }

        let response = self
            .http_client
            .post(format!("{}/create_group", self.base_url))
            .bearer_auth(&access_token)
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        let json_response: SplitwiseCreateGroupResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;
        check_reported_errors(json_response.errors)?;
        let mut group = json_response
            .group
            .ok_or_else(|| SplitProviderError::InvalidResponse("No group in response".into()))?;
        // It can also report them inside the group.
        check_reported_errors(group.errors.take())?;
        Ok(group.into())
    }

    async fn validate_credentials(&self, credentials: &Value) -> Result<bool, SplitProviderError> {
        let access_token = Self::get_access_token(credentials)?;

        let response = self
            .http_client
            .get(format!("{}/get_current_user", self.base_url))
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        Ok(response.status().is_success())
    }

    async fn refresh_credentials(
        &self,
        credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError> {
        // Check if token is expired
        if !Self::is_token_expired(credentials) {
            return Ok(None); // No refresh needed
        }

        let refresh_token = Self::get_refresh_token(credentials)?;

        // Get OAuth config from environment
        let client_id = std::env::var("SPLITWISE_CLIENT_ID").map_err(|_| {
            SplitProviderError::ConfigurationError("SPLITWISE_CLIENT_ID not set".to_string())
        })?;
        let client_secret = std::env::var("SPLITWISE_CLIENT_SECRET").map_err(|_| {
            SplitProviderError::ConfigurationError("SPLITWISE_CLIENT_SECRET not set".to_string())
        })?;

        // Request new tokens
        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh_token),
            ("client_id", &client_id),
            ("client_secret", &client_secret),
        ];

        let response = self
            .http_client
            .post(format!("{}/oauth/token", Self::OAUTH_BASE_URL))
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(Self::map_status_error(status, &body));
        }

        // Parse token response
        let token_response: SplitwiseTokenResponse = serde_json::from_str(&body)
            .map_err(|e| SplitProviderError::InvalidResponse(e.to_string()))?;

        // Calculate expiration time
        let expires_at = Utc::now() + chrono::Duration::seconds(token_response.expires_in);

        // Build new credentials
        let new_credentials = json!({
            "access_token": token_response.access_token,
            "refresh_token": token_response.refresh_token.unwrap_or_else(|| refresh_token.clone()),
            "token_expires_at": expires_at.to_rfc3339(),
            "splitwise_user_id": credentials.get("splitwise_user_id")
        });

        Ok(Some(new_credentials))
    }
}

/// Fail on errors Splitwise reports in a successful answer. It sends `{}` when there are none.
fn check_reported_errors(errors: Option<Value>) -> Result<(), SplitProviderError> {
    let none = match &errors {
        None | Some(Value::Null) => true,
        Some(Value::Object(map)) => map.is_empty(),
        Some(Value::Array(list)) => list.is_empty(),
        Some(_) => false,
    };
    match errors {
        Some(errors) if !none => Err(SplitProviderError::ApiError(format!(
            "Splitwise errors: {}",
            errors
        ))),
        _ => Ok(()),
    }
}

/// The `details` text with the marker after the notes, never twice.
fn with_moc_marker(notes: &str) -> String {
    if notes.contains(MOC_MARKER) {
        notes.to_string()
    } else if notes.trim().is_empty() {
        MOC_MARKER.to_string()
    } else {
        format!("{notes}\n\n{MOC_MARKER}")
    }
}

/// The `group_id` form value for `update_expense`, or `None` to omit it.
///
/// A target group wins. Otherwise `0` (Splitwise's "non-group expenses") when the
/// expense must leave the group MOC put it in (#111), and nothing at all when the
/// provider's own grouping should be left alone.
fn update_group_param(group_id: Option<i64>, remove_from_group: bool) -> Option<String> {
    match (group_id, remove_from_group) {
        (Some(group_id), _) => Some(group_id.to_string()),
        (None, true) => Some("0".to_string()),
        (None, false) => None,
    }
}

#[cfg(test)]
mod group_param_tests {
    use super::update_group_param;

    #[test]
    fn a_target_group_is_sent_as_is() {
        assert_eq!(update_group_param(Some(42), false), Some("42".to_string()));
        assert_eq!(update_group_param(Some(42), true), Some("42".to_string()));
    }

    #[test]
    fn leaving_a_group_sends_zero() {
        assert_eq!(update_group_param(None, true), Some("0".to_string()));
    }

    #[test]
    fn an_ungrouped_edit_omits_the_parameter() {
        assert_eq!(update_group_param(None, false), None);
    }
}

// Splitwise API response types

#[derive(Debug, Deserialize)]
struct SplitwiseExpenseResponse {
    expenses: Option<Vec<SplitwiseExpense>>,
    errors: Option<Value>,
}

/// Minimal expense for create/update responses
#[derive(Debug, Deserialize)]
struct SplitwiseExpense {
    id: i64,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    cost: Option<String>,
    #[serde(default)]
    currency_code: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    deleted_at: Option<String>,
    #[serde(default)]
    users: Option<Vec<SplitwiseExpenseUser>>,
    /// Who owes whom because of this expense
    #[serde(default)]
    repayments: Option<Vec<SplitwiseRepayment>>,
}

impl SplitwiseExpense {
    /// What the expense changed between the user and a friend.
    fn between(self, user_id: &str, friend_id: &str) -> Result<SharedExpense, SplitProviderError> {
        let missing = |what: &str| {
            SplitProviderError::InvalidResponse(format!("Expense {} has no {what}", self.id))
        };
        let users: Vec<(String, &SplitwiseExpenseUser)> = self
            .users
            .iter()
            .flatten()
            .map(|user| (user.user.id.to_string(), user))
            .collect();
        let shares: Vec<PersonShare<'_>> = users
            .iter()
            .map(|(id, user)| PersonShare {
                user_id: id,
                paid: user.paid_share.as_deref().unwrap_or("0"),
                owed: user.owed_share.as_deref().unwrap_or("0"),
            })
            .collect();
        let repayments = self
            .repayments
            .iter()
            .flatten()
            .map(|r| {
                Ok(Repayment {
                    from: r.from.to_string(),
                    to: r.to.to_string(),
                    amount: parse_amount(&r.amount)?,
                })
            })
            .collect::<Result<Vec<_>, SplitProviderError>>()?;
        Ok(SharedExpense {
            external_expense_id: self.id.to_string(),
            amount: owed_between(user_id, friend_id, &shares, &repayments)?,
            currency_code: self
                .currency_code
                .clone()
                .ok_or_else(|| missing("currency"))?,
            description: self.description.clone().unwrap_or_default(),
            date: self.date.clone().unwrap_or_default(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct SplitwiseRepayment {
    from: i64,
    to: i64,
    amount: String,
}

/// Response for GET /get_expense/{id}
#[derive(Debug, Deserialize)]
struct SplitwiseOneExpense {
    expense: SplitwiseExpense,
}

/// Response for GET /get_friends
#[derive(Debug, Deserialize)]
struct SplitwiseFriends {
    friends: Vec<SplitwiseFriend>,
}

/// Response for GET /get_friend/{id}
#[derive(Debug, Deserialize)]
struct SplitwiseOneFriend {
    friend: SplitwiseFriend,
}

/// Names are left out on purpose: a friend without a last name still has a balance.
#[derive(Debug, Deserialize)]
struct SplitwiseFriend {
    id: i64,
    /// Empty when settled
    #[serde(default)]
    balance: Option<Vec<SplitwiseBalance>>,
}

#[derive(Debug, Deserialize)]
struct SplitwiseBalance {
    currency_code: String,
    /// Positive when the friend owes the user
    amount: String,
}

#[derive(Debug, Deserialize)]
struct SplitwiseExpenseUser {
    user: SplitwiseUserInfo,
    #[serde(default)]
    paid_share: Option<String>,
    #[serde(default)]
    owed_share: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SplitwiseUserInfo {
    id: i64,
    #[serde(default)]
    first_name: Option<String>,
    #[serde(default)]
    last_name: Option<String>,
}

/// Response for GET /get_expenses
#[derive(Debug, Deserialize)]
struct SplitwiseGetExpensesResponse {
    expenses: Option<Vec<SplitwiseExpense>>,
}

/// Response for GET /get_groups
#[derive(Debug, Deserialize)]
struct SplitwiseGetGroupsResponse {
    groups: Option<Vec<SplitwiseGroup>>,
}

#[derive(Debug, Deserialize)]
struct SplitwiseGroup {
    id: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    members: Option<Vec<SplitwiseUserInfo>>,
    #[serde(default)]
    errors: Option<Value>,
}

impl From<SplitwiseGroup> for ExternalGroup {
    fn from(group: SplitwiseGroup) -> Self {
        Self {
            external_group_id: group.id.to_string(),
            name: group.name.unwrap_or_else(|| format!("Group {}", group.id)),
            members: group
                .members
                .unwrap_or_default()
                .into_iter()
                .map(|member| ExternalGroupMember {
                    external_user_id: member.id.to_string(),
                    first_name: member.first_name.unwrap_or_default(),
                    last_name: member.last_name.unwrap_or_default(),
                })
                .collect(),
        }
    }
}

/// Response for POST /create_group
#[derive(Debug, Deserialize)]
struct SplitwiseCreateGroupResponse {
    group: Option<SplitwiseGroup>,
    #[serde(default)]
    errors: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct SplitwiseDeleteResponse {
    success: bool,
}

#[derive(Debug, Deserialize)]
struct SplitwiseTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
}
