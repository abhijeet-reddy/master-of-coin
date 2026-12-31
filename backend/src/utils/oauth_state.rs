//! OAuth state parameter utilities.
//!
//! Provides functions to create and verify signed OAuth state parameters
//! that embed the user_id. This allows the OAuth callback endpoint to
//! identify the user without requiring authentication (since the callback
//! is a browser redirect from the OAuth provider).
//!
//! The state is encrypted using AES-256-GCM with the same ENCRYPTION_KEY
//! used for credential storage, preventing tampering.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, OsRng},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::env;
use thiserror::Error;
use uuid::Uuid;

use crate::types::ZerodhaProduct;

#[derive(Debug, Error)]
pub enum OAuthStateError {
    #[error("Encryption key not configured")]
    KeyNotConfigured,

    #[error("Invalid key format: {0}")]
    InvalidKeyFormat(String),

    #[error("Failed to create state: {0}")]
    CreationFailed(String),

    #[error("Invalid state: {0}")]
    ValidationFailed(String),
}

/// Get the encryption key from environment variable
fn get_key() -> Result<Vec<u8>, OAuthStateError> {
    let key_b64 = env::var("ENCRYPTION_KEY").map_err(|_| OAuthStateError::KeyNotConfigured)?;
    base64::engine::general_purpose::STANDARD
        .decode(key_b64.trim())
        .map_err(|e| OAuthStateError::InvalidKeyFormat(e.to_string()))
}

/// Create a signed OAuth state parameter that embeds the user_id.
///
/// Format: base64url([12-byte nonce][AES-GCM encrypted "user_id:random_nonce"])
///
/// # Arguments
///
/// * `user_id` - The authenticated user's UUID to embed in the state
///
/// # Returns
///
/// A URL-safe base64-encoded encrypted state string
pub fn create_signed_state(user_id: Uuid) -> Result<String, OAuthStateError> {
    let key_bytes = get_key()?;
    if key_bytes.len() != 32 {
        return Err(OAuthStateError::InvalidKeyFormat(format!(
            "Key must be 32 bytes, got {}",
            key_bytes.len()
        )));
    }

    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?;

    // Generate random nonce for AES-GCM
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    // Generate random padding to make each state unique
    let mut random_pad = [0u8; 16];
    OsRng.fill_bytes(&mut random_pad);
    let random_hex: String = random_pad.iter().map(|b| format!("{:02x}", b)).collect();

    // Plaintext: "user_id:random_hex"
    let plaintext = format!("{}:{}", user_id, random_hex);

    // Encrypt
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?;

    // Prepend nonce to ciphertext and encode as URL-safe base64
    let mut result = nonce_bytes.to_vec();
    result.extend_from_slice(&ciphertext);

    Ok(BASE64URL.encode(&result))
}

/// Verify and extract user_id from a signed OAuth state parameter.
///
/// # Arguments
///
/// * `state` - The state parameter received from the OAuth callback
///
/// # Returns
///
/// The user_id (UUID) that was embedded in the state
pub fn verify_signed_state(state: &str) -> Result<Uuid, OAuthStateError> {
    let key_bytes = get_key()?;
    if key_bytes.len() != 32 {
        return Err(OAuthStateError::InvalidKeyFormat(format!(
            "Key must be 32 bytes, got {}",
            key_bytes.len()
        )));
    }

    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| OAuthStateError::ValidationFailed(e.to_string()))?;

    // Decode from URL-safe base64
    let encrypted_bytes = BASE64URL
        .decode(state.trim())
        .map_err(|e| OAuthStateError::ValidationFailed(format!("Base64 decode error: {}", e)))?;

    if encrypted_bytes.len() < 12 {
        return Err(OAuthStateError::ValidationFailed(
            "State too short".to_string(),
        ));
    }

    // Extract nonce and ciphertext
    let (nonce_bytes, ciphertext) = encrypted_bytes.split_at(12);
    let nonce = Nonce::from_slice(nonce_bytes);

    // Decrypt
    let plaintext = cipher.decrypt(nonce, ciphertext).map_err(|_| {
        OAuthStateError::ValidationFailed(
            "Decryption failed - invalid or tampered state".to_string(),
        )
    })?;

    let plaintext_str = String::from_utf8(plaintext)
        .map_err(|_| OAuthStateError::ValidationFailed("Invalid UTF-8 in state".to_string()))?;

    // Parse "user_id:random_hex" - user_id is a UUID (hyphens, no colons)
    // Use rfind to split at the last colon, keeping the full UUID intact
    let colon_pos = plaintext_str
        .rfind(':')
        .ok_or_else(|| OAuthStateError::ValidationFailed("Invalid state format".to_string()))?;

    let user_id_str = &plaintext_str[..colon_pos];

    Uuid::parse_str(user_id_str)
        .map_err(|_| OAuthStateError::ValidationFailed("Invalid user_id in state".to_string()))
}

/// Encrypt the text of a state parameter. Changing any of it makes [`open`] fail.
fn seal(plaintext: &str) -> Result<String, OAuthStateError> {
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let sealed = cipher()?
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_bytes())
        .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?;
    Ok(BASE64URL.encode([nonce.as_slice(), &sealed].concat()))
}

fn open(state: &str) -> Result<String, OAuthStateError> {
    let invalid = || OAuthStateError::ValidationFailed("Invalid or changed state".to_string());
    let sealed = BASE64URL.decode(state.trim()).map_err(|_| invalid())?;
    let (nonce, ciphertext) = sealed.split_at_checked(12).ok_or_else(invalid)?;
    let plaintext = cipher()?
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| invalid())?;
    String::from_utf8(plaintext).map_err(|_| invalid())
}

fn cipher() -> Result<Aes256Gcm, OAuthStateError> {
    Aes256Gcm::new_from_slice(&get_key()?)
        .map_err(|e| OAuthStateError::InvalidKeyFormat(e.to_string()))
}

/// How long a Zerodha sign-in may take.
const ZERODHA_STATE_MINUTES: i64 = 15;

/// What a Zerodha sign-in was started for. Survives the round trip in `redirect_params`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZerodhaState {
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub product: ZerodhaProduct,
    /// Signing in with a key that was just entered, not with the stored one.
    pub new_key: bool,
}

/// The name keeps a state made for another provider from being used here.
#[derive(Serialize, Deserialize)]
struct TimedZerodhaState {
    zerodha: ZerodhaState,
    started_at: DateTime<Utc>,
}

pub fn create_zerodha_state(
    state: ZerodhaState,
    now: DateTime<Utc>,
) -> Result<String, OAuthStateError> {
    let timed = TimedZerodhaState {
        zerodha: state,
        started_at: now,
    };
    seal(
        &serde_json::to_string(&timed)
            .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?,
    )
}

/// Read a state made by [`create_zerodha_state`], unless it was changed or is too old.
pub fn verify_zerodha_state(
    state: &str,
    now: DateTime<Utc>,
) -> Result<ZerodhaState, OAuthStateError> {
    let timed: TimedZerodhaState = serde_json::from_str(&open(state)?)
        .map_err(|_| OAuthStateError::ValidationFailed("Not a Zerodha state".to_string()))?;
    if now - timed.started_at > Duration::minutes(ZERODHA_STATE_MINUTES) {
        return Err(OAuthStateError::ValidationFailed(
            "The state has expired".to_string(),
        ));
    }
    Ok(timed.zerodha)
}

/// Create a signed OAuth state parameter that embeds user_id and account_id.
///
/// Used by bank provider OAuth flows where both IDs need to survive the redirect.
/// Format: base64url([12-byte nonce][AES-GCM encrypted "user_id:account_id:random_hex"])
pub fn create_bank_oauth_state(user_id: Uuid, account_id: Uuid) -> Result<String, OAuthStateError> {
    let key_bytes = get_key()?;
    if key_bytes.len() != 32 {
        return Err(OAuthStateError::InvalidKeyFormat(format!(
            "Key must be 32 bytes, got {}",
            key_bytes.len()
        )));
    }

    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?;

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let mut random_pad = [0u8; 8];
    OsRng.fill_bytes(&mut random_pad);
    let random_hex: String = random_pad.iter().map(|b| format!("{:02x}", b)).collect();

    // Plaintext: "user_id:account_id:random_hex"
    let plaintext = format!("{}:{}:{}", user_id, account_id, random_hex);

    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| OAuthStateError::CreationFailed(e.to_string()))?;

    let mut result = nonce_bytes.to_vec();
    result.extend_from_slice(&ciphertext);

    Ok(BASE64URL.encode(&result))
}

/// Verify and extract user_id + account_id from a bank OAuth state parameter.
///
/// # Returns
///
/// Tuple of (user_id, account_id)
pub fn verify_bank_oauth_state(state: &str) -> Result<(Uuid, Uuid), OAuthStateError> {
    let key_bytes = get_key()?;
    if key_bytes.len() != 32 {
        return Err(OAuthStateError::InvalidKeyFormat(format!(
            "Key must be 32 bytes, got {}",
            key_bytes.len()
        )));
    }

    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| OAuthStateError::ValidationFailed(e.to_string()))?;

    let encrypted_bytes = BASE64URL
        .decode(state.trim())
        .map_err(|e| OAuthStateError::ValidationFailed(format!("Base64 decode error: {}", e)))?;

    if encrypted_bytes.len() < 12 {
        return Err(OAuthStateError::ValidationFailed(
            "State too short".to_string(),
        ));
    }

    let (nonce_bytes, ciphertext) = encrypted_bytes.split_at(12);
    let nonce = Nonce::from_slice(nonce_bytes);

    let plaintext = cipher.decrypt(nonce, ciphertext).map_err(|_| {
        OAuthStateError::ValidationFailed(
            "Decryption failed - invalid or tampered state".to_string(),
        )
    })?;

    let plaintext_str = String::from_utf8(plaintext)
        .map_err(|_| OAuthStateError::ValidationFailed("Invalid UTF-8 in state".to_string()))?;

    // Parse "user_id:account_id:random_hex" — split from the end
    let last_colon = plaintext_str
        .rfind(':')
        .ok_or_else(|| OAuthStateError::ValidationFailed("Invalid state format".to_string()))?;
    let before_last = &plaintext_str[..last_colon];
    let second_colon = before_last
        .rfind(':')
        .ok_or_else(|| OAuthStateError::ValidationFailed("Invalid state format".to_string()))?;

    let user_id_str = &before_last[..second_colon];
    let account_id_str = &before_last[second_colon + 1..];

    let user_id = Uuid::parse_str(user_id_str)
        .map_err(|_| OAuthStateError::ValidationFailed("Invalid user_id in state".to_string()))?;
    let account_id = Uuid::parse_str(account_id_str).map_err(|_| {
        OAuthStateError::ValidationFailed("Invalid account_id in state".to_string())
    })?;

    Ok((user_id, account_id))
}
