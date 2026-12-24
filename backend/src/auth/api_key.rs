use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use blake2::{Blake2b, Digest, digest::consts::U32};
use rand::{Rng, distributions::Alphanumeric};
use rand_core::OsRng;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::auth::argon2_gate;
use crate::errors::ApiError;

/// Prefix for all Master of Coin API keys
const API_KEY_PREFIX: &str = "moc_";

/// Length of the random part of the API key (after prefix)
const API_KEY_RANDOM_LENGTH: usize = 32;

/// Generate a new API key
///
/// # Returns
/// * `String` - A new API key in the format `moc_<32_random_chars>`
///
/// # Format
/// - Prefix: `moc_` (Master of Coin)
/// - Length: 36 characters total (4 prefix + 32 random)
/// - Character set: alphanumeric (a-z, A-Z, 0-9)
/// - Example: `moc_k7Hj9pL2mN4qR8sT1vW3xY5zA6bC`
///
/// # Security
/// - Uses cryptographically secure random number generator (OsRng)
/// - Each key is unique with ~62^32 possible combinations
pub fn generate_api_key() -> String {
    let random_part: String = rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(API_KEY_RANDOM_LENGTH)
        .map(char::from)
        .collect();

    format!("{}{}", API_KEY_PREFIX, random_part)
}

/// Extract the key prefix for display purposes
///
/// # Arguments
/// * `api_key` - The full API key
///
/// # Returns
/// * `String` - The first 12 characters of the key (e.g., "moc_k7Hj9pL2")
///
/// # Purpose
/// The prefix is stored in the database and shown to users to help them
/// identify keys without exposing the full key value.
pub fn extract_key_prefix(api_key: &str) -> String {
    api_key.chars().take(12).collect()
}

/// Hash an API key using Argon2
///
/// # Arguments
/// * `api_key` - The plain text API key to hash
///
/// # Returns
/// * `Result<String, ApiError>` - The hashed API key string or an error
///
/// # Security
/// - Uses Argon2id with default configuration (same as passwords)
/// - Generates a random salt using OsRng (cryptographically secure)
/// - Never logs the API key or hash
/// - Constant-time comparison when verifying
pub fn hash_api_key(api_key: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();

    argon2_gate::run(|| argon2.hash_password(api_key.as_bytes(), &salt))
        .map(|hash| hash.to_string())
        .map_err(|e| {
            tracing::error!("Failed to hash API key: {}", e);
            ApiError::Internal
        })
}

/// Verify an API key against a hash
///
/// # Arguments
/// * `api_key` - The plain text API key to verify
/// * `hash` - The API key hash to verify against
///
/// # Returns
/// * `Result<bool, ApiError>` - True if API key matches, false otherwise
///
/// # Security
/// - Uses constant-time comparison to prevent timing attacks
/// - Never logs the API key or hash
pub fn verify_api_key(api_key: &str, hash: &str) -> Result<bool, ApiError> {
    let parsed_hash = PasswordHash::new(hash).map_err(|e| {
        tracing::error!("Failed to parse API key hash: {}", e);
        ApiError::Internal
    })?;

    Ok(argon2_gate::run(|| {
        Argon2::default()
            .verify_password(api_key.as_bytes(), &parsed_hash)
            .is_ok()
    }))
}

/// One API key this process has already verified with Argon2 (#127).
struct VerifiedKey {
    /// The stored Argon2 hash the key was verified against. A different stored hash
    /// for the same id is a miss.
    key_hash: String,
    /// BLAKE2b-256 of the plain key that passed.
    digest: [u8; 32],
    /// Argon2 verifications run for this key id (observability for the #127 tests).
    argon2_runs: u64,
}

/// Upper bound on remembered keys; the map is cleared when it is full.
const VERIFIED_KEY_CACHE_LIMIT: usize = 1024;

static VERIFIED_KEYS: LazyLock<Mutex<HashMap<Uuid, VerifiedKey>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn digest(api_key: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Blake2b::<U32>::digest(api_key.as_bytes()));
    out
}

/// Verify an API key, running Argon2 only the first time this process sees it.
///
/// #127: Argon2 allocates ~19 MiB per verify and used to run on EVERY API-key request,
/// which is what walked the server up to its 128 MiB cap and OOM-killed it under a burst.
/// The key is 32 random alphanumeric characters (~190 bits), so once Argon2 has accepted
/// it, comparing a BLAKE2b digest of it in constant time is as safe as re-running Argon2.
///
/// The caller still loads the key row on every request and filters on `status = active`,
/// so a revoked key never reaches this function, and the expiry check runs as before.
/// A wrong key for a cached id is a digest mismatch and falls through to Argon2.
pub fn verify_api_key_cached(key_id: Uuid, api_key: &str, hash: &str) -> Result<bool, ApiError> {
    let presented = digest(api_key);
    {
        let cache = VERIFIED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key_id)
            && entry.key_hash == hash
            && bool::from(entry.digest.ct_eq(&presented))
        {
            return Ok(true);
        }
    }

    let verified = verify_api_key(api_key, hash)?;

    let mut cache = VERIFIED_KEYS.lock().unwrap_or_else(|e| e.into_inner());
    let runs = cache.get(&key_id).map_or(0, |entry| entry.argon2_runs) + 1;
    if verified {
        if cache.len() >= VERIFIED_KEY_CACHE_LIMIT && !cache.contains_key(&key_id) {
            cache.clear();
        }
        cache.insert(
            key_id,
            VerifiedKey {
                key_hash: hash.to_string(),
                digest: presented,
                argon2_runs: runs,
            },
        );
    } else if let Some(entry) = cache.get_mut(&key_id) {
        entry.argon2_runs = runs;
    }
    Ok(verified)
}

/// How many times Argon2 has run for `key_id` through [`verify_api_key_cached`].
pub fn argon2_verifications(key_id: Uuid) -> u64 {
    VERIFIED_KEYS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key_id)
        .map_or(0, |entry| entry.argon2_runs)
}

/// Validate API key format
///
/// # Arguments
/// * `api_key` - The API key to validate
///
/// # Returns
/// * `bool` - True if the key has the correct format
///
/// # Format Requirements
/// - Must start with "moc_"
/// - Must be exactly 36 characters long
/// - Must contain only alphanumeric characters after prefix
pub fn is_valid_api_key_format(api_key: &str) -> bool {
    if !api_key.starts_with(API_KEY_PREFIX) {
        return false;
    }

    if api_key.len() != API_KEY_PREFIX.len() + API_KEY_RANDOM_LENGTH {
        return false;
    }

    // Check that the part after prefix is alphanumeric
    api_key[API_KEY_PREFIX.len()..]
        .chars()
        .all(|c| c.is_ascii_alphanumeric())
}
