use bigdecimal::BigDecimal;
use std::str::FromStr;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{NewTransaction, NewTransactionSplit},
    repositories,
};

/// Debt information for a person
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PersonDebt {
    pub person_id: Uuid,
    pub person_name: String,
    pub debt_amount: String, // Positive means they owe you, negative means you owe them
}

/// Calculate debt for a specific person
/// Returns positive if they owe you, negative if you owe them
pub async fn calculate_debt_for_person(
    pool: &DbPool,
    person_id: Uuid,
    user_id: Uuid,
) -> Result<String, ApiError> {
    // Verify person ownership
    let person = repositories::person::find_by_id(pool, person_id).await?;
    if person.user_id != user_id {
        tracing::warn!(
            "User {} attempted to calculate debt for person {} owned by {}",
            user_id,
            person_id,
            person.user_id
        );
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    // Get all splits for this person
    let splits = repositories::person::list_splits_for_person(pool, person_id).await?;

    // Sum all split amounts
    // Positive amounts mean they owe you (you paid for them)
    // Negative amounts mean you owe them (they paid for you)
    let total_debt: BigDecimal = splits.iter().map(|split| split.amount.clone()).sum();

    Ok(total_debt.to_string())
}

/// Get all debts for a user (all people they've shared expenses with)
pub async fn get_all_debts_for_user(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<Vec<PersonDebt>, ApiError> {
    // Get all user's people
    let people = repositories::person::list_by_user(pool, user_id).await?;

    let mut debts = Vec::new();

    for person in people {
        // Get splits for this person
        let splits = repositories::person::list_splits_for_person(pool, person.id).await?;

        // Calculate total debt
        let total_debt: BigDecimal = splits.iter().map(|split| split.amount.clone()).sum();

        // Only include if there's an actual debt (non-zero)
        if total_debt != BigDecimal::from(0) {
            debts.push(PersonDebt {
                person_id: person.id,
                person_name: person.name,
                debt_amount: total_debt.to_string(),
            });
        }
    }

    Ok(debts)
}

/// Settle debt with a person
/// Creates a settlement transaction to record the payment.
///
/// The `amount` parameter should be a positive value representing the settlement size.
/// The backend determines the transaction sign based on the current debt direction:
/// - If they owe you (positive debt): creates income transaction (you receive payment)
/// - If you owe them (negative debt): creates expense transaction (you make payment)
pub async fn settle_debt(
    pool: &DbPool,
    person_id: Uuid,
    user_id: Uuid,
    amount: f64,
    account_id: Uuid,
) -> Result<(), ApiError> {
    // Verify person ownership
    let person = repositories::person::find_by_id(pool, person_id).await?;
    if person.user_id != user_id {
        tracing::warn!(
            "User {} attempted to settle debt with person {} owned by {}",
            user_id,
            person_id,
            person.user_id
        );
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    // Verify account ownership
    let account = repositories::account::find_by_id(pool, account_id).await?;
    if account.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Account does not belong to user".to_string(),
        ));
    }

    // Validate amount (must be positive — backend determines the sign)
    if amount <= 0.0 {
        return Err(ApiError::Validation(
            "Settlement amount must be positive".to_string(),
        ));
    }

    // Convert amount to BigDecimal (always positive at this point)
    let abs_amount = BigDecimal::from_str(&amount.to_string()).map_err(|e| {
        tracing::error!("Failed to convert settlement amount: {}", e);
        ApiError::Validation("Invalid settlement amount".to_string())
    })?;

    // Look up the current debt to determine the settlement direction
    let current_debt = calculate_debt_for_person(pool, person_id, user_id).await?;
    let debt_value = BigDecimal::from_str(&current_debt).map_err(|e| {
        tracing::error!("Unparseable debt amount {:?}: {}", current_debt, e);
        ApiError::Internal
    })?;

    // Determine signed transaction amount based on debt direction:
    // - Positive debt (they owe you) → you receive payment → positive transaction
    // - Negative debt (you owe them) → you make payment → negative transaction
    let signed_amount = if debt_value > BigDecimal::from(0) {
        abs_amount.clone()
    } else {
        -abs_amount.clone()
    };

    // Create settlement transaction
    let settlement_transaction = NewTransaction {
        user_id,
        account_id,
        category_id: None,
        title: format!("Debt settlement with {}", person.name),
        amount: signed_amount,
        date: chrono::Utc::now(),
        notes: Some(format!("Settlement of debt with {}", person.name)),
        split_group_id: None,
    };

    // Create a split to offset the debt.
    // The split always has the opposite sign of the debt:
    // - Positive debt (they owe you) → negative split to reduce their debt
    // - Negative debt (you owe them) → positive split to reduce your debt
    let split_amount = if debt_value > BigDecimal::from(0) {
        -abs_amount
    } else {
        abs_amount
    };

    // The settlement transaction and its offsetting split are written together (#116):
    // a failed split used to leave a settlement that moved money without reducing the
    // debt.
    repositories::in_transaction(pool, "settle_debt", move |conn| {
        let transaction =
            repositories::transaction::create_transaction_conn(conn, settlement_transaction)?;
        let new_split = NewTransactionSplit {
            transaction_id: transaction.id,
            person_id,
            amount: split_amount,
            // A settlement records money that changed hands outside the split provider, so
            // it is never pushed. Persisting that intent is what stops a later edit of the
            // row from creating an expense the settle deliberately did not (#92).
            sync_skipped: true,
        };
        repositories::transaction::create_split_conn(conn, new_split)?;
        Ok(())
    })
    .await?;

    tracing::info!(
        "Settled debt of {} with person {} for user {}",
        amount,
        person_id,
        user_id
    );

    Ok(())
}
