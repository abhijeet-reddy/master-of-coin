//! Bank connection endpoints keep the connection across a disconnect (#141).
//!
//! Tests cover:
//! - DELETE /api/v1/bank-providers/:id keeps the row (still listed, inactive,
//!   `disconnected_at` set) and its import history
//! - POST /api/v1/bank-providers/:id/sync is refused while disconnected, and
//!   after a reconnect until a bank account is linked again
//! - POST /api/v1/transactions/bulk-create reports rows already imported
//!   instead of creating duplicates

use crate::common::*;
use chrono::{Duration, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    models::bank_provider::BankProviderResponse, repositories, schema::bank_sync_records,
    services::bank_sync_service, utils::encryption,
};
use serde_json::json;
use uuid::Uuid;

fn creds(access: &str) -> serde_json::Value {
    let json = json!({
        "access_token": access,
        "refresh_token": "refresh-1",
        "token_expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
    });
    serde_json::Value::String(encryption::encrypt_credentials(&json).unwrap())
}

fn record_count(provider_id: Uuid) -> i64 {
    let mut conn = get_test_db_pool().get().unwrap();
    bank_sync_records::table
        .filter(bank_sync_records::bank_provider_id.eq(provider_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

#[tokio::test]
async fn test_disconnect_keeps_the_connection_and_reconnect_needs_a_relink() {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, "bank141api").await;
    let _cleanup = UserCleanup {
        pool: get_test_db_pool(),
        user_id: auth.user.id,
    };
    let account = create_test_account(&server, &auth.token, "Current").await;
    let pool = get_test_db_pool();

    let provider =
        bank_sync_service::store_connection(&pool, auth.user.id, account.id, creds("token-1"))
            .await
            .unwrap();
    repositories::bank_provider::update_external_account_id(&pool, provider.id, "ext-1")
        .await
        .unwrap();

    // Import two bank rows through the import page's endpoint.
    let body = json!({
        "account_id": account.id,
        "transactions": [
            { "account_id": account.id, "title": "Coffee", "amount": "-3.20", "date": "2026-12-01T10:00:00Z" },
            { "account_id": account.id, "title": "Lunch", "amount": "-11.40", "date": "2026-12-02T12:00:00Z" }
        ],
        "bank_sync_metadata": { "bank_provider_id": provider.id, "external_transaction_ids": ["t-1", "t-2"] }
    });
    let resp = post_authenticated(
        &server,
        "/api/v1/transactions/bulk-create",
        &auth.token,
        &body,
    )
    .await;
    assert_status(&resp, 200);
    let created: serde_json::Value = extract_json(resp);
    assert_eq!(created["data"]["created"], 2);

    // The same rows again: nothing new, both reported as already imported.
    let resp = post_authenticated(
        &server,
        "/api/v1/transactions/bulk-create",
        &auth.token,
        &body,
    )
    .await;
    assert_status(&resp, 200);
    let again: serde_json::Value = extract_json(resp);
    assert_eq!(again["data"]["created"], 0);
    assert_eq!(again["data"]["errors"].as_array().unwrap().len(), 2);
    assert_eq!(record_count(provider.id), 2);

    // Disconnect keeps the row.
    let path = format!("/api/v1/bank-providers/{}", provider.id);
    assert_status(
        &delete_authenticated(&server, &path, &auth.token).await,
        204,
    );

    let list: Vec<BankProviderResponse> =
        extract_json(get_authenticated(&server, "/api/v1/bank-providers", &auth.token).await);
    let row = list
        .iter()
        .find(|p| p.id == provider.id)
        .expect("still listed");
    assert!(!row.is_active);
    assert!(row.disconnected_at.is_some());
    assert_eq!(record_count(provider.id), 2, "history kept");

    let sync_path = format!("/api/v1/bank-providers/{}/sync", provider.id);
    let resp = post_authenticated(&server, &sync_path, &auth.token, &json!({})).await;
    assert_status(&resp, 400);

    // Reconnect: same id, active, but the bank account must be picked again.
    let again =
        bank_sync_service::store_connection(&pool, auth.user.id, account.id, creds("token-2"))
            .await
            .unwrap();
    assert_eq!(again.id, provider.id);

    let list: Vec<BankProviderResponse> =
        extract_json(get_authenticated(&server, "/api/v1/bank-providers", &auth.token).await);
    let row = list.iter().find(|p| p.id == provider.id).unwrap();
    assert!(row.is_active);
    assert!(row.disconnected_at.is_none());
    assert!(row.external_account_id.is_none());

    let resp = post_authenticated(&server, &sync_path, &auth.token, &json!({})).await;
    assert_status(&resp, 400);
    assert!(
        resp.text().contains("link a bank account"),
        "{}",
        resp.text()
    );

    repositories::bank_provider::update_external_account_id(&pool, provider.id, "ext-1")
        .await
        .unwrap();
    let resp = post_authenticated(&server, &sync_path, &auth.token, &json!({})).await;
    assert_status(&resp, 202);
}

fn linked_txn(provider_id: Uuid, external_id: &str) -> Uuid {
    let mut conn = get_test_db_pool().get().unwrap();
    bank_sync_records::table
        .filter(bank_sync_records::bank_provider_id.eq(provider_id))
        .filter(bank_sync_records::external_transaction_id.eq(external_id))
        .select(bank_sync_records::transaction_id)
        .first::<Option<Uuid>>(&mut conn)
        .unwrap()
        .expect("linked")
}

/// #58: restoring a deleted import while its re-import is live is refused (409),
/// and allowed once the re-import is deleted too.
#[tokio::test]
async fn test_restore_after_reimport_is_refused_until_the_copy_is_deleted() {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, "bank58api").await;
    let _cleanup = UserCleanup {
        pool: get_test_db_pool(),
        user_id: auth.user.id,
    };
    let account = create_test_account(&server, &auth.token, "Current").await;
    let pool = get_test_db_pool();
    let provider =
        bank_sync_service::store_connection(&pool, auth.user.id, account.id, creds("token-1"))
            .await
            .unwrap();

    let body = json!({
        "account_id": account.id,
        "transactions": [
            { "account_id": account.id, "title": "Coffee", "amount": "-3.20", "date": "2026-12-01T10:00:00Z" }
        ],
        "bank_sync_metadata": { "bank_provider_id": provider.id, "external_transaction_ids": ["t-58"] }
    });
    let import = || {
        post_authenticated(
            &server,
            "/api/v1/transactions/bulk-create",
            &auth.token,
            &body,
        )
    };
    assert_status(&import().await, 200);
    let original = linked_txn(provider.id, "t-58");

    let txn_path = |id: Uuid| format!("/api/v1/transactions/{id}");
    assert_status(
        &delete_authenticated(&server, &txn_path(original), &auth.token).await,
        200,
    );
    let again: serde_json::Value = extract_json(import().await);
    assert_eq!(
        again["data"]["created"], 1,
        "a deleted import can be imported again"
    );
    let copy = linked_txn(provider.id, "t-58");
    assert_ne!(copy, original);

    let restore_path = format!("/api/v1/transactions/{original}/restore");
    let resp = post_authenticated(&server, &restore_path, &auth.token, &json!({})).await;
    assert_status(&resp, 409);
    assert!(resp.text().contains("imported again"), "{}", resp.text());
    assert_eq!(linked_txn(provider.id, "t-58"), copy);

    // Delete the copy: the original comes back and takes the link with it.
    assert_status(
        &delete_authenticated(&server, &txn_path(copy), &auth.token).await,
        200,
    );
    let resp = post_authenticated(&server, &restore_path, &auth.token, &json!({})).await;
    assert_status(&resp, 200);
    assert_eq!(linked_txn(provider.id, "t-58"), original);
}
