//! Dividing one transaction between several categories (#348).
//!
//! A transaction has one category, or two or more parts that add up exactly to its amount.
//! Everything that writes parts goes through [`PartPlan`]. Everything that changes the
//! amount of a stored transaction runs [`ensure_parts_fit`] in the same database
//! transaction: an amount its parts don't add up to is refused, never spread over them.

use std::collections::{HashMap, HashSet};

use bigdecimal::{BigDecimal, Signed, Zero};
use diesel::PgConnection;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        TransactionResponse,
        transaction::CategoryFilter,
        transaction_part::{
            MatchedParts, NewTransactionPart, TransactionPartInput, TransactionPartResponse,
        },
    },
    repositories::{self, transaction_part::PartWithShare},
    utils::decimal::{is_finer_than_cents, money_string},
};

/// Most parts one transaction can have.
pub const MAX_PARTS: usize = 50;
const MAX_NOTE_LEN: usize = 255;

/// The parts one transaction is going to have. The default has none.
#[derive(Debug, Default)]
pub struct PartPlan {
    parts: Vec<TransactionPartInput>,
}

impl PartPlan {
    /// Applies the rules that need no database. No parts means one category.
    pub fn new(parts: Vec<TransactionPartInput>, amount: &BigDecimal) -> Result<Self, ApiError> {
        let refuse = |message: String| Err(ApiError::Validation(message));
        if parts.is_empty() {
            return Ok(Self::default());
        }
        if parts.len() < 2 {
            return refuse("Divide a transaction into at least two parts".to_string());
        }
        if parts.len() > MAX_PARTS {
            return refuse(format!("A transaction can have at most {MAX_PARTS} parts"));
        }
        for part in &parts {
            if part.amount.is_zero() {
                return refuse("The amount of a part cannot be zero".to_string());
            }
            if is_finer_than_cents(&part.amount) {
                return refuse(format!("Part amount {} is finer than a cent", part.amount));
            }
            if part.amount.is_negative() != amount.is_negative() {
                return refuse(
                    "Every part must have the same sign as the transaction amount".to_string(),
                );
            }
            let note_len = part.note.as_ref().map_or(0, |note| note.chars().count());
            if note_len > MAX_NOTE_LEN {
                return refuse(format!(
                    "The note of a part must not exceed {MAX_NOTE_LEN} characters"
                ));
            }
        }
        let total: BigDecimal = parts.iter().map(|part| &part.amount).sum();
        if total != *amount {
            return refuse(format!(
                "The parts add up to {}, but the transaction amount is {}",
                money_string(&total),
                money_string(amount)
            ));
        }
        Ok(Self { parts })
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Give the transaction exactly these parts. The caller makes sure that a divided
    /// transaction has no category of its own.
    pub fn write(
        self,
        conn: &mut PgConnection,
        user_id: Uuid,
        transaction_id: Uuid,
    ) -> Result<(), ApiError> {
        let categories: HashSet<Uuid> = self.parts.iter().filter_map(|p| p.category_id).collect();
        for category_id in categories {
            if repositories::category::find_by_id_conn(conn, category_id)?.user_id != user_id {
                return Err(ApiError::Unauthorized(
                    "Category does not belong to user".to_string(),
                ));
            }
        }
        if !self.is_empty()
            && repositories::transfer::find_transfer_by_transaction_id_conn(conn, transaction_id)?
                .is_some()
        {
            return Err(ApiError::Validation(
                "A transfer can't be divided between categories".to_string(),
            ));
        }
        let rows: Vec<NewTransactionPart> = self
            .parts
            .into_iter()
            .zip(0..)
            .map(|(part, position)| NewTransactionPart {
                transaction_id,
                category_id: part.category_id,
                amount: part.amount,
                note: part.note.filter(|note| !note.trim().is_empty()),
                position,
            })
            .collect();
        repositories::transaction_part::replace_conn(conn, transaction_id, &rows)
    }
}

/// Refuse an amount that the transaction's stored parts don't add up to. Run it after the
/// amount is written, on the same connection, so a refusal rolls the change back.
pub fn ensure_parts_fit(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    amount: &BigDecimal,
) -> Result<(), ApiError> {
    let parts = repositories::transaction_part::list_conn(conn, &[transaction_id])?;
    let total: BigDecimal = parts.iter().map(|part| &part.amount).sum();
    if parts.is_empty() || total == *amount {
        return Ok(());
    }
    Err(ApiError::Validation(format!(
        "This transaction is divided between categories, and the parts add up to {}, not {}. \
         Change the parts together with the amount.",
        money_string(&total),
        money_string(amount)
    )))
}

/// The one category a divided transaction shows to clients that only know `category_id`:
/// that of its largest part that has one, the first of them when they are equal.
fn main_category(parts: &[PartWithShare]) -> Option<Uuid> {
    parts
        .iter()
        .filter(|part| part.category_id.is_some())
        .min_by_key(|part| -part.amount.abs())
        .and_then(|part| part.category_id)
}

/// For an update that says nothing about the parts. A client that only knows `category_id`
/// sends back the one it was given ([`main_category`]), which must not undo the division:
/// it is taken out of the update. A different one is refused, because it is not clear which
/// part is meant.
pub fn keep_divided(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    category_id: &mut Option<Option<Uuid>>,
) -> Result<(), ApiError> {
    let Some(requested) = *category_id else {
        return Ok(());
    };
    let stored = repositories::transaction_part::list_conn(conn, &[transaction_id])?;
    if stored.is_empty() {
        return Ok(());
    }
    if requested != main_category(&stored) {
        return Err(ApiError::Validation(
            "This transaction is divided between categories. Change its parts, or remove them \
             to give it one category."
                .to_string(),
        ));
    }
    *category_id = None;
    Ok(())
}

/// Fill in the parts of `transactions`, and the category they stand for. With the
/// `category_id` filter of a list, also what the matching parts add up to.
pub async fn attach(
    pool: &DbPool,
    transactions: &mut [TransactionResponse],
    filter: Option<&CategoryFilter>,
) -> Result<(), ApiError> {
    let ids: Vec<Uuid> = transactions.iter().map(|t| t.id).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows = repositories::in_transaction(pool, "list transaction parts", move |conn| {
        repositories::transaction_part::list_conn(conn, &ids)
    })
    .await?;
    let mut by_transaction: HashMap<Uuid, Vec<PartWithShare>> = HashMap::new();
    for row in rows {
        by_transaction
            .entry(row.transaction_id)
            .or_default()
            .push(row);
    }
    for transaction in transactions {
        let Some(parts) = by_transaction.remove(&transaction.id) else {
            continue;
        };
        transaction.category_id = main_category(&parts);
        transaction.matched = filter.map(|filter| {
            let matching = || parts.iter().filter(|part| filter.matches(part.category_id));
            let amount: BigDecimal = matching().map(|part| &part.amount).sum();
            let user_share: BigDecimal = matching().map(|part| &part.user_share).sum();
            MatchedParts {
                amount: money_string(&amount),
                user_share: money_string(&user_share),
            }
        });
        transaction.parts = parts
            .into_iter()
            .map(|part| TransactionPartResponse {
                id: part.id,
                category_id: part.category_id,
                amount: money_string(&part.amount),
                note: part.note,
                user_share: money_string(&part.user_share),
            })
            .collect();
    }
    Ok(())
}
