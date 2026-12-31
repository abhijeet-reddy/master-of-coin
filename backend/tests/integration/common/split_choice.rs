//! Sending a split in a test, now that nothing is sent unless somebody chose it (#365).

use diesel::prelude::*;
use master_of_coin_backend::errors::ApiResult;
use master_of_coin_backend::models::split_link::{ReviewReason, SplitLinkAction, SplitLinkInput};
use master_of_coin_backend::schema::{split_link_reviews as reviews, split_providers};
use master_of_coin_backend::services::split_sync_service::SplitSyncService;
use master_of_coin_backend::types::SplitProviderType;
use uuid::Uuid;

/// Answer everything that waits on this transaction with "create a new entry", tried once
/// already. A second try first looks for what the first may have left on the provider, so a
/// matching expense is linked and nothing is ever added twice.
///
/// A split that a test wrote straight to the database is listed by its first sync, so call
/// this after one. [`SendSplit::send_split`] does both.
pub fn choose_new_entry(transaction_id: Uuid) {
    let mut conn = super::get_test_db_pool().get().unwrap();
    let open: Vec<(Uuid, SplitProviderType)> = reviews::table
        .inner_join(split_providers::table)
        .filter(reviews::transaction_id.eq(transaction_id))
        .filter(reviews::choice.is_null())
        .select((reviews::id, split_providers::provider_type))
        .load(&mut conn)
        .unwrap();
    for (id, provider_type) in open {
        let choice = SplitLinkInput {
            provider_type,
            action: SplitLinkAction::Create,
            seen: None,
        };
        diesel::update(reviews::table.find(id))
            .set((
                reviews::choice.eq(serde_json::json!(choice)),
                reviews::reason.eq(ReviewReason::NotAsked.as_str()),
                reviews::attempted.eq(true),
            ))
            .execute(&mut conn)
            .unwrap();
    }
}

pub trait SendSplit {
    /// Sync a transaction whose user picked "create a new entry" wherever it has no expense.
    fn send_split(
        &self,
        transaction_id: Uuid,
    ) -> impl Future<Output = ApiResult<serde_json::Value>> + Send;
}

impl SendSplit for SplitSyncService {
    async fn send_split(&self, transaction_id: Uuid) -> ApiResult<serde_json::Value> {
        choose_new_entry(transaction_id);
        let first = self.sync_transaction(transaction_id).await;
        if waits(transaction_id) {
            choose_new_entry(transaction_id);
            return self.sync_transaction(transaction_id).await;
        }
        first
    }
}

/// Whether something on it is still to be chosen.
fn waits(transaction_id: Uuid) -> bool {
    let mut conn = super::get_test_db_pool().get().unwrap();
    let query = reviews::table
        .filter(reviews::transaction_id.eq(transaction_id))
        .filter(reviews::choice.is_null());
    diesel::select(diesel::dsl::exists(query))
        .get_result(&mut conn)
        .unwrap()
}
