use chrono::{Duration, Utc};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::env;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SplitwiseOAuthError {
    #[error("OAuth configuration error: {0}")]
    ConfigurationError(String),

    #[error("Network error: {0}")]
    NetworkError(String),

    #[error("Invalid response: {0}")]
    InvalidResponse(String),

    #[error("OAuth error: {0}")]
    OAuthError(String),
}

/// Splitwise OAuth2 token response
#[derive(Debug, Serialize, Deserialize)]
pub struct SplitwiseTokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i64>,
    pub token_type: String,
}

/// The Splitwise user who connected.
///
/// Only the id is read. Splitwise sends `null` for a name or email the user doesn't
/// have, and a missing one must not stop them from connecting (#351).
#[derive(Debug, Serialize, Deserialize)]
pub struct SplitwiseUser {
    pub id: i64,
}

/// Read the user from the body of Splitwise's `get_current_user` answer
///
/// # Errors
///
/// Returns `SplitwiseOAuthError::InvalidResponse` if the body names no user with an id
pub fn read_splitwise_user(body: &str) -> Result<SplitwiseUser, SplitwiseOAuthError> {
    // The user is nested under the "user" key
    let json_response: Value = serde_json::from_str(body)
        .map_err(|e| SplitwiseOAuthError::InvalidResponse(e.to_string()))?;

    let user_data = json_response
        .get("user")
        .ok_or_else(|| SplitwiseOAuthError::InvalidResponse("Missing 'user' field".to_string()))?;

    serde_json::from_value(user_data.clone())
        .map_err(|e| SplitwiseOAuthError::InvalidResponse(e.to_string()))
}

/// Splitwise OAuth2 service
pub struct SplitwiseOAuth {
    http_client: Client,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    token_url: String,
}

impl SplitwiseOAuth {
    const AUTHORIZE_URL: &'static str = "https://secure.splitwise.com/oauth/authorize";
    const TOKEN_URL: &'static str = "https://secure.splitwise.com/oauth/token";
    const USER_INFO_URL: &'static str = "https://secure.splitwise.com/api/v3.0/get_current_user";

    /// Create a new SplitwiseOAuth instance from environment variables, sending its
    /// requests through `http_client`
    ///
    /// # Errors
    ///
    /// Returns `SplitwiseOAuthError::ConfigurationError` if required environment variables are not set
    pub fn from_env(http_client: Client) -> Result<Self, SplitwiseOAuthError> {
        let client_id = env::var("SPLITWISE_CLIENT_ID").map_err(|_| {
            SplitwiseOAuthError::ConfigurationError("SPLITWISE_CLIENT_ID not set".to_string())
        })?;
        let client_secret = env::var("SPLITWISE_CLIENT_SECRET").map_err(|_| {
            SplitwiseOAuthError::ConfigurationError("SPLITWISE_CLIENT_SECRET not set".to_string())
        })?;
        let redirect_uri = env::var("SPLITWISE_REDIRECT_URI").map_err(|_| {
            SplitwiseOAuthError::ConfigurationError("SPLITWISE_REDIRECT_URI not set".to_string())
        })?;

        Ok(Self::new(
            http_client,
            client_id,
            client_secret,
            redirect_uri,
        ))
    }

    /// Create a new SplitwiseOAuth instance from the app's own credentials
    pub fn new(
        http_client: Client,
        client_id: String,
        client_secret: String,
        redirect_uri: String,
    ) -> Self {
        Self {
            http_client,
            client_id,
            client_secret,
            redirect_uri,
            token_url: Self::TOKEN_URL.to_string(),
        }
    }

    /// Ask for tokens at `token_url` instead of Splitwise (for tests)
    pub fn with_token_url(mut self, token_url: impl Into<String>) -> Self {
        self.token_url = token_url.into();
        self
    }

    /// Generate the Splitwise OAuth authorization URL
    ///
    /// # Arguments
    ///
    /// * `state` - CSRF protection state parameter (should be cryptographically random)
    ///
    /// # Returns
    ///
    /// Full authorization URL to redirect the user to
    pub fn generate_auth_url(&self, state: String) -> String {
        format!(
            "{}?client_id={}&response_type=code&redirect_uri={}&state={}",
            Self::AUTHORIZE_URL,
            urlencoding::encode(&self.client_id),
            urlencoding::encode(&self.redirect_uri),
            urlencoding::encode(&state)
        )
    }

    /// Exchange authorization code for access tokens
    ///
    /// The answer holds the access token, so its body goes into neither the log nor an
    /// error: errors are logged and sent to the browser (#387).
    ///
    /// # Arguments
    ///
    /// * `code` - Authorization code from OAuth callback
    ///
    /// # Returns
    ///
    /// Access token, refresh token, and expiration info
    ///
    /// # Errors
    ///
    /// Returns error if token exchange fails
    pub async fn exchange_code_for_tokens(
        &self,
        code: String,
    ) -> Result<SplitwiseTokens, SplitwiseOAuthError> {
        tracing::info!(
            "Exchanging authorization code for tokens (redirect_uri: {})",
            self.redirect_uri
        );

        let params = [
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
        ];

        let response = self
            .http_client
            .post(&self.token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitwiseOAuthError::NetworkError(e.to_string()))?;

        let status = response.status();
        tracing::info!("Splitwise token response: HTTP {}", status);

        if !status.is_success() {
            return Err(SplitwiseOAuthError::OAuthError(format!(
                "Token exchange failed: HTTP {}",
                status
            )));
        }

        let body = response
            .text()
            .await
            .map_err(|e| SplitwiseOAuthError::NetworkError(e.to_string()))?;

        // serde's own message can quote a value from the body, so only the place is given
        serde_json::from_str(&body).map_err(|e| {
            SplitwiseOAuthError::InvalidResponse(format!(
                "Splitwise's token answer could not be read (line {}, column {})",
                e.line(),
                e.column()
            ))
        })
    }

    /// Refresh an expired access token
    ///
    /// # Arguments
    ///
    /// * `refresh_token` - Refresh token from previous authorization
    ///
    /// # Returns
    ///
    /// New access token and refresh token
    pub async fn refresh_access_token(
        &self,
        refresh_token: String,
    ) -> Result<SplitwiseTokens, SplitwiseOAuthError> {
        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh_token),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
        ];

        let response = self
            .http_client
            .post(Self::TOKEN_URL)
            .form(&params)
            .send()
            .await
            .map_err(|e| SplitwiseOAuthError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(SplitwiseOAuthError::OAuthError(format!(
                "Token refresh failed: HTTP {}: {}",
                status, body
            )));
        }

        serde_json::from_str(&body).map_err(|e| SplitwiseOAuthError::InvalidResponse(e.to_string()))
    }

    /// Get Splitwise user information
    ///
    /// # Arguments
    ///
    /// * `access_token` - Valid Splitwise access token
    ///
    /// # Returns
    ///
    /// The user's Splitwise ID
    pub async fn get_splitwise_user_info(
        &self,
        access_token: String,
    ) -> Result<SplitwiseUser, SplitwiseOAuthError> {
        let response = self
            .http_client
            .get(Self::USER_INFO_URL)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SplitwiseOAuthError::NetworkError(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Failed to read response body".to_string());

        if !status.is_success() {
            return Err(SplitwiseOAuthError::OAuthError(format!(
                "Failed to get user info: HTTP {}: {}",
                status, body
            )));
        }

        read_splitwise_user(&body)
    }

    /// Build complete credentials JSON from tokens and user info
    ///
    /// # Arguments
    ///
    /// * `tokens` - OAuth tokens from Splitwise
    /// * `user_id` - Splitwise user ID
    ///
    /// # Returns
    ///
    /// JSON value ready to be encrypted and stored
    pub fn build_credentials(tokens: &SplitwiseTokens, user_id: i64) -> Value {
        // Default to 1 year expiry if not provided by Splitwise
        let expires_in = tokens.expires_in.unwrap_or(365 * 24 * 3600);
        let expires_at = Utc::now() + Duration::seconds(expires_in);

        json!({
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token.as_deref().unwrap_or(""),
            "token_expires_at": expires_at.to_rfc3339(),
            "splitwise_user_id": user_id
        })
    }
}
