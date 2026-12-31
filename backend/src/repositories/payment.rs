//! Which transactions are payments between the user and other people (#364).

use diesel::prelude::*;
use uuid::Uuid;

use crate::{errors::ApiError, models::payment::Payment, schema::payments};

/// Leaves out payments, for queries over transactions `t` that add up income or spending.
pub const NOT_A_PAYMENT: &str =
    "NOT EXISTS (SELECT 1 FROM payments pay WHERE pay.transaction_id = t.id)";

pub fn list_conn(
    conn: &mut PgConnection,
    transaction_ids: &[Uuid],
) -> Result<Vec<Payment>, ApiError> {
    Ok(payments::table
        .filter(payments::transaction_id.eq_any(transaction_ids))
        .select(Payment::as_select())
        .load(conn)?)
}

pub fn exists_conn(conn: &mut PgConnection, transaction_id: Uuid) -> Result<bool, ApiError> {
    Ok(
        diesel::select(diesel::dsl::exists(payments::table.find(transaction_id)))
            .get_result(conn)?,
    )
}

pub fn store_conn(conn: &mut PgConnection, payment: &Payment) -> Result<(), ApiError> {
    diesel::insert_into(payments::table)
        .values(payment)
        .on_conflict(payments::transaction_id)
        .do_update()
        .set(payment)
        .execute(conn)?;
    Ok(())
}

/// Make it an ordinary transaction again.
pub fn delete_conn(conn: &mut PgConnection, transaction_id: Uuid) -> Result<(), ApiError> {
    diesel::delete(payments::table.find(transaction_id)).execute(conn)?;
    Ok(())
}
