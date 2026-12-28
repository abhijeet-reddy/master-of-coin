//! Import service for handling transaction imports
//!
//! This module provides functionality for:
//! - Duplicate detection against existing transactions
//! - Summary calculation for parsed transactions
//! - Import validation and orchestration

use bigdecimal::{BigDecimal, RoundingMode};
use chrono::{DateTime, Duration, Utc};
use std::str::FromStr;
use uuid::Uuid;

use crate::{
    db::DbPool,
    errors::ApiError,
    models::{
        DuplicateMatch, ImportSummary, ParsedTransaction, TransactionFilter, TransactionResponse,
        bank_sync::{BankMatchCandidate, BankTransactionMatches, FetchedBankTransaction},
        transaction::MAX_LIST_LIMIT,
    },
    repositories,
    services::transaction_service,
    types::ConfidenceLevel,
};

/// How far apart in days a CSV row and an existing transaction are compared.
const CSV_MATCH_DAYS: i64 = 1;

/// The same for bank rows. Wider, because a bank posts a payment up to a few
/// days (a long weekend) after the day the user wrote down.
const BANK_MATCH_DAYS: i64 = 5;

/// Fetch EVERY existing transaction of the account from `window_days` before the
/// first of `dates` to `window_days` after the last.
///
/// One page used to be trusted to hold them all, and the list cap cut it to the
/// 100 newest, so an older duplicate went unflagged (#87). Walk the pages until
/// the server's own count is reached.
async fn load_existing(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    dates: &[DateTime<Utc>],
    window_days: i64,
) -> Result<Vec<TransactionResponse>, ApiError> {
    let (Some(first), Some(last)) = (dates.iter().min(), dates.iter().max()) else {
        return Ok(Vec::new());
    };
    let window = Duration::days(window_days);
    let first_day = first.date_naive() - window;
    let last_day = last.date_naive() + window;

    let base_filter = TransactionFilter {
        account_id: Some(vec![account_id]),
        start_date: Some(first_day.and_hms_opt(0, 0, 0).unwrap().and_utc()),
        end_date: Some(last_day.and_hms_opt(23, 59, 59).unwrap().and_utc()),
        limit: Some(MAX_LIST_LIMIT),
        ..Default::default()
    };
    let expected = transaction_service::count_transactions(pool, user_id, base_filter.clone())
        .await?
        .max(0) as usize;
    let mut existing = Vec::with_capacity(expected);
    while existing.len() < expected {
        let page = transaction_service::list_transactions(
            pool,
            user_id,
            TransactionFilter {
                offset: Some(existing.len() as i64),
                ..base_filter.clone()
            },
        )
        .await?;
        if page.is_empty() {
            // Rows were removed between the count and this page; what we have
            // is everything that is still there.
            break;
        }
        existing.extend(page);
    }
    Ok(existing)
}

/// How an incoming row compares to one existing transaction.
struct Comparison {
    confidence: ConfidenceLevel,
    matched_on: Vec<String>,
    days_apart: i64,
}

/// The one duplicate rule, shared by CSV and bank imports. `None` means no match:
/// the amounts differ or the days are more than `window_days` apart.
fn compare_existing(
    amount: &BigDecimal,
    date: DateTime<Utc>,
    existing: &TransactionResponse,
    window_days: i64,
) -> Result<Option<Comparison>, ApiError> {
    let existing_amount = BigDecimal::from_str(&existing.amount).map_err(|_| ApiError::Internal)?;
    let days_apart = (date.date_naive() - existing.date.date_naive())
        .num_days()
        .abs();
    // The amount is the most distinctive field, so it has to match exactly.
    if *amount != existing_amount || days_apart > window_days {
        return Ok(None);
    }
    let (confidence, matched_on): (_, &[&str]) = if days_apart > 0 {
        (ConfidenceLevel::Low, &["amount"])
    } else if date.time() == existing.date.time() {
        (ConfidenceLevel::High, &["date", "time", "amount"])
    } else {
        (ConfidenceLevel::Medium, &["date", "amount"])
    };
    Ok(Some(Comparison {
        confidence,
        matched_on: matched_on.iter().map(|f| f.to_string()).collect(),
        days_apart,
    }))
}

/// Find the existing transactions each new bank row may already be (#183).
///
/// Looks at live transactions, so the answer is right even when the sync job is
/// old. Unlike [`check_duplicates`] it returns every candidate, including the
/// weaker ones a few days apart, because the user decides. Transactions already
/// linked to a bank row are left out: they can't be linked twice.
pub async fn find_bank_matches(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    rows: &[FetchedBankTransaction],
) -> Result<Vec<BankTransactionMatches>, ApiError> {
    let dates: Vec<DateTime<Utc>> = rows.iter().map(|r| r.date).collect();
    let mut existing = load_existing(pool, user_id, account_id, &dates, BANK_MATCH_DAYS).await?;
    let linked = repositories::bank_sync::find_linked_transaction_ids(
        pool,
        existing.iter().map(|t| t.id).collect(),
    )
    .await?;
    existing.retain(|t| !linked.contains(&t.id));

    let mut matches = Vec::new();
    for row in rows {
        let Ok(amount) = BigDecimal::from_str(&row.amount) else {
            continue;
        };
        // Compare in cents, the precision the import would store.
        let amount = amount.with_scale_round(2, RoundingMode::HalfUp);
        let mut candidates = Vec::new();
        for tx in &existing {
            if let Some(found) = compare_existing(&amount, row.date, tx, BANK_MATCH_DAYS)? {
                candidates.push(BankMatchCandidate {
                    transaction_id: tx.id,
                    title: tx.title.clone(),
                    date: tx.date,
                    amount: tx.amount.clone(),
                    confidence: found.confidence,
                    days_apart: found.days_apart,
                    transfer_info: tx.transfer_info.clone(),
                });
            }
        }
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_by_key(|c| (c.days_apart, (c.date - row.date).num_seconds().abs()));
        matches.push(BankTransactionMatches {
            external_id: row.external_id.clone(),
            candidates,
        });
    }
    Ok(matches)
}

/// Check for potential duplicate transactions against database
///
/// Strategy:
/// - NO duplicate detection within CSV file (assume CSV has no internal duplicates)
/// - ONLY check against existing transactions in database
/// - Scoring system:
///   - HIGH confidence: date + time + amount all match
///   - MEDIUM confidence: date + amount match, time differs
///   - LOW confidence: no match
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `user_id` - User ID for filtering transactions
/// * `account_id` - Account ID for filtering transactions
/// * `transactions` - Mutable slice of parsed transactions to check
///
/// # Errors
///
/// Returns `ApiError` if database query fails
pub async fn check_duplicates(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    transactions: &mut [ParsedTransaction],
) -> Result<(), ApiError> {
    if transactions.is_empty() {
        return Ok(());
    }

    let dates: Vec<DateTime<Utc>> = transactions.iter().map(|t| t.date).collect();
    let existing = load_existing(pool, user_id, account_id, &dates, CSV_MATCH_DAYS).await?;

    // Check each parsed transaction against existing ones
    for parsed in transactions.iter_mut() {
        let mut best_match: Option<(Uuid, ConfidenceLevel, Vec<String>, DateTime<Utc>)> = None;

        for existing_tx in &existing {
            let Some(found) =
                compare_existing(&parsed.amount, parsed.date, existing_tx, CSV_MATCH_DAYS)?
            else {
                continue;
            };
            let (confidence, matched_fields) = (found.confidence, found.matched_on);

            // Update best match if this is better than current best
            let should_update = if let Some((_, current_confidence, _, _)) = &best_match {
                // Prefer higher confidence levels
                matches!(
                    (current_confidence, &confidence),
                    (ConfidenceLevel::Low, ConfidenceLevel::Medium)
                        | (ConfidenceLevel::Low, ConfidenceLevel::High)
                        | (ConfidenceLevel::Medium, ConfidenceLevel::High)
                )
            } else {
                true // No match yet
            };

            if should_update {
                best_match = Some((existing_tx.id, confidence, matched_fields, existing_tx.date));
            }
        }

        // Flag as duplicate if confidence meets threshold
        if let Some((tx_id, confidence, matched_on, matched_date)) = best_match {
            if confidence.is_duplicate() {
                parsed.is_potential_duplicate = true;
                parsed.duplicate_match = Some(DuplicateMatch {
                    transaction_id: tx_id,
                    confidence,
                    matched_on,
                    matched_date,
                });
            }
        }
    }

    Ok(())
}

/// Calculate summary statistics for parsed transactions
///
/// # Arguments
///
/// * `transactions` - Slice of parsed transactions
///
/// # Returns
///
/// Returns `ImportSummary` with statistics
pub fn calculate_summary(transactions: &[ParsedTransaction]) -> ImportSummary {
    let total = transactions.len();
    let income = transactions
        .iter()
        .filter(|t| t.amount > BigDecimal::from(0))
        .count();
    let expenses = transactions
        .iter()
        .filter(|t| t.amount < BigDecimal::from(0))
        .count();
    let duplicates = transactions
        .iter()
        .filter(|t| t.is_potential_duplicate)
        .count();
    let invalid = transactions.iter().filter(|t| !t.is_valid).count();

    ImportSummary {
        total,
        income,
        expenses,
        duplicates,
        invalid,
    }
}
