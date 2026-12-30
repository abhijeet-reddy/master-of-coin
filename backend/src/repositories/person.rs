use bigdecimal::BigDecimal;
use diesel::prelude::*;
use diesel::sql_types::{Array, BigInt, Numeric, Uuid as DieselUuid};
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::person::{NewPerson, Person, UpdatePerson},
    schema::people,
    types::CurrencyCode,
};

/// Create a new person
pub async fn create_person(
    pool: &DbPool,
    user_id: Uuid,
    new_person: NewPerson,
) -> Result<Person, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || create_person_conn(&mut conn, user_id, new_person))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`create_person`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn create_person_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    new_person: NewPerson,
) -> Result<Person, ApiError> {
    diesel::insert_into(people::table)
        .values(&new_person)
        .get_result(conn)
        .map_err(|e| {
            tracing::error!("Failed to create person for user {}: {}", user_id, e);
            ApiError::from(e)
        })
}

/// Find person by ID
pub async fn find_by_id(pool: &DbPool, person_id: Uuid) -> Result<Person, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        people::table.find(person_id).first(&mut conn).map_err(|e| {
            tracing::error!("Failed to find person by id {}: {}", person_id, e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// List all people for a user
pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<Person>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        people::table
            .filter(people::user_id.eq(user_id))
            .order(people::name.asc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list people for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Update person
///
/// Uses double-Option pattern for nullable fields:
/// - `None` → field absent, don't change
/// - `Some(None)` → field sent as null, set to NULL
/// - `Some(Some(val))` → field sent with value, set to val
pub async fn update_person(
    pool: &DbPool,
    person_id: Uuid,
    updates: UpdatePerson,
) -> Result<Person, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        // Apply updates one at a time
        if let Some(name) = updates.name {
            diesel::update(people::table.find(person_id))
                .set(people::name.eq(name))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update person name {}: {}", person_id, e);
                    ApiError::from(e)
                })?;
        }
        // Double-Option: Some(None) → set NULL, Some(Some(v)) → set v, None → skip
        if let Some(email_value) = updates.email {
            diesel::update(people::table.find(person_id))
                .set(people::email.eq(email_value))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update person email {}: {}", person_id, e);
                    ApiError::from(e)
                })?;
        }
        if let Some(phone_value) = updates.phone {
            diesel::update(people::table.find(person_id))
                .set(people::phone.eq(phone_value))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update person phone {}: {}", person_id, e);
                    ApiError::from(e)
                })?;
        }
        if let Some(notes_value) = updates.notes {
            diesel::update(people::table.find(person_id))
                .set(people::notes.eq(notes_value))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update person notes {}: {}", person_id, e);
                    ApiError::from(e)
                })?;
        }

        // Return the updated person
        people::table.find(person_id).first(&mut conn).map_err(|e| {
            tracing::error!("Failed to fetch updated person {}: {}", person_id, e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete person
pub async fn delete_person(pool: &DbPool, person_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::delete(people::table.find(person_id))
            .execute(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to delete person {}: {}", person_id, e);
                ApiError::from(e)
            })
            .map(|_| ())
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Helper to build PersonResponse with split config populated
pub async fn build_person_response_with_config(
    pool: &DbPool,
    person: Person,
) -> Result<crate::models::person::PersonResponse, ApiError> {
    use crate::models::person::{PersonResponse, PersonSplitConfigInfo};

    let mut response = PersonResponse::from(person.clone());

    // Try to fetch split config
    if let Some(config) =
        crate::repositories::person_split_config::find_by_person_id(pool, person.id).await?
    {
        // Fetch provider to get type
        if let Some(provider) =
            crate::repositories::split_provider::find_by_id(pool, config.split_provider_id).await?
        {
            response.split_config = Some(PersonSplitConfigInfo {
                split_provider_id: config.split_provider_id,
                provider_type: provider.provider_type,
                external_user_id: config.external_user_id,
            });
        }
    }

    Ok(response)
}

/// What the live splits with a person come to in one currency.
#[derive(Debug, QueryableByName)]
pub struct PersonCurrencyTotal {
    #[diesel(sql_type = DieselUuid)]
    pub person_id: Uuid,
    #[diesel(sql_type = crate::schema::sql_types::CurrencyCode)]
    pub currency: CurrencyCode,
    /// Sum of the positive splits.
    #[diesel(sql_type = Numeric)]
    pub owes_me: BigDecimal,
    /// Sum of the negative splits, as a positive number.
    #[diesel(sql_type = Numeric)]
    pub i_owe: BigDecimal,
    #[diesel(sql_type = BigInt)]
    pub transaction_count: i64,
}

/// Split totals per person and account currency, leaving out trashed transactions.
///
/// A split has no currency of its own: it is in its account's. Grouping by it here means
/// no caller is handed amounts it could add up across currencies by mistake (#347).
pub async fn split_totals_by_currency(
    pool: &DbPool,
    person_ids: Vec<Uuid>,
) -> Result<Vec<PersonCurrencyTotal>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::sql_query(
            "SELECT s.person_id, a.currency, \
                    COALESCE(SUM(s.amount) FILTER (WHERE s.amount > 0), 0) AS owes_me, \
                    COALESCE(SUM(-s.amount) FILTER (WHERE s.amount < 0), 0) AS i_owe, \
                    COUNT(DISTINCT s.transaction_id) AS transaction_count \
             FROM transaction_splits s \
             JOIN transactions t ON t.id = s.transaction_id \
             JOIN accounts a ON a.id = t.account_id \
             WHERE s.person_id = ANY($1) AND t.is_deleted = false \
             GROUP BY s.person_id, a.currency \
             ORDER BY s.person_id, a.currency",
        )
        .bind::<Array<DieselUuid>, _>(&person_ids)
        .load(&mut conn)
        .map_err(|e| {
            tracing::error!(
                "Failed to total splits for {} people: {}",
                person_ids.len(),
                e
            );
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Connection-scoped lookup, so an error message built inside a database transaction
/// can name a person without needing an `.await`.
pub fn find_by_id_conn(
    conn: &mut diesel::PgConnection,
    person_id: Uuid,
) -> Result<Person, ApiError> {
    use diesel::prelude::*;
    Ok(people::table.find(person_id).first::<Person>(conn)?)
}
