//! The parts of transactions divided between categories (#348).

use bigdecimal::BigDecimal;
use diesel::prelude::*;
use diesel::sql_types::{Array, Integer, Nullable, Numeric, Text, Uuid as DieselUuid};
use uuid::Uuid;

use crate::{
    errors::ApiError, models::transaction_part::NewTransactionPart, schema::transaction_parts,
};

/// The category of a transaction `t` or, when it is divided, of its part `p`. For queries
/// that LEFT JOIN the parts: a divided transaction has no category of its own.
pub const CATEGORY: &str = "COALESCE(p.category_id, t.category_id)";

/// The amount that goes with [`CATEGORY`].
pub const AMOUNT: &str = "COALESCE(p.amount, t.amount)";

/// The parts of the transaction `t` of the surrounding query, for `JOIN LATERAL (..) p`.
///
/// `user_share` is what a part adds to a budget. Other people's shares are spread over the
/// parts in proportion to their size, in whole cents: each part takes the rounded running
/// total less the one before it, so the parts always add up to exactly what the whole
/// transaction counts for. The amount of a bill someone else paid is the user's share
/// already, so nothing is taken off it, not even when the payer owes them (#374).
pub const PARTS_OF_T: &str = "SELECT tp.id, tp.category_id, tp.amount, tp.note, tp.position, \
        ABS(tp.amount) \
        - ROUND(SUM(ABS(tp.amount)) OVER w * others.owed / ABS(t.amount), 2) \
        + ROUND((SUM(ABS(tp.amount)) OVER w - ABS(tp.amount)) * others.owed / ABS(t.amount), 2) \
        AS user_share \
    FROM transaction_parts tp \
    CROSS JOIN (SELECT COALESCE(SUM(ts.amount), 0) AS owed FROM transaction_splits ts \
                WHERE ts.transaction_id = t.id AND ts.amount > 0 \
                  AND NOT EXISTS (SELECT 1 FROM debt_transaction_metadata d \
                                  WHERE d.transaction_id = t.id)) others \
    WHERE tp.transaction_id = t.id \
    WINDOW w AS (ORDER BY tp.position)";

#[derive(Debug, Clone, QueryableByName)]
pub struct PartWithShare {
    #[diesel(sql_type = DieselUuid)]
    pub transaction_id: Uuid,
    #[diesel(sql_type = DieselUuid)]
    pub id: Uuid,
    #[diesel(sql_type = Nullable<DieselUuid>)]
    pub category_id: Option<Uuid>,
    #[diesel(sql_type = Numeric)]
    pub amount: BigDecimal,
    #[diesel(sql_type = Nullable<Text>)]
    pub note: Option<String>,
    #[diesel(sql_type = Integer)]
    pub position: i32,
    #[diesel(sql_type = Numeric)]
    pub user_share: BigDecimal,
}

/// The parts of these transactions, each transaction's in order.
pub fn list_conn(
    conn: &mut PgConnection,
    transaction_ids: &[Uuid],
) -> Result<Vec<PartWithShare>, ApiError> {
    if transaction_ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(diesel::sql_query(format!(
        "SELECT t.id AS transaction_id, p.* \
         FROM transactions t JOIN LATERAL ({PARTS_OF_T}) p ON true \
         WHERE t.id = ANY($1) ORDER BY t.id, p.position"
    ))
    .bind::<Array<DieselUuid>, _>(transaction_ids)
    .load(conn)?)
}

/// Whether the transaction is divided.
pub fn exist_conn(conn: &mut PgConnection, transaction_id: Uuid) -> Result<bool, ApiError> {
    Ok(diesel::select(diesel::dsl::exists(
        transaction_parts::table.filter(transaction_parts::transaction_id.eq(transaction_id)),
    ))
    .get_result(conn)?)
}

/// Replace the transaction's parts with `parts`; none removes them.
pub fn replace_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    parts: &[NewTransactionPart],
) -> Result<(), ApiError> {
    diesel::delete(
        transaction_parts::table.filter(transaction_parts::transaction_id.eq(transaction_id)),
    )
    .execute(conn)?;
    diesel::insert_into(transaction_parts::table)
        .values(parts)
        .execute(conn)?;
    Ok(())
}
