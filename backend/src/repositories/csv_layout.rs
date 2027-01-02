//! The CSV columns each user has matched (#445).

use diesel::prelude::*;
use diesel::upsert::excluded;
use uuid::Uuid;

use crate::{DbPool, errors::ApiError, models::csv_layout::CsvLayoutRow, schema::csv_layouts};

pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<CsvLayoutRow>, ApiError> {
    super::in_transaction(pool, "list_csv_layouts", move |conn| {
        Ok(csv_layouts::table
            .filter(csv_layouts::user_id.eq(user_id))
            .order(csv_layouts::updated_at.desc())
            .select(CsvLayoutRow::as_select())
            .load(conn)?)
    })
    .await
}

/// Remember this layout, in place of the one for the same column names.
pub async fn upsert(pool: &DbPool, layout: CsvLayoutRow) -> Result<(), ApiError> {
    use csv_layouts as t;
    super::in_transaction(pool, "upsert_csv_layout", move |conn| {
        diesel::insert_into(t::table)
            .values(&layout)
            .on_conflict((t::user_id, t::header_key))
            .do_update()
            .set((
                t::picks.eq(excluded(t::picks)),
                t::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;
        Ok(())
    })
    .await
}
