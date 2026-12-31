//! SplitPro 2.2 answers with a friend's expenses 50 at a time (#392).
//!
//! The same is expected of SplitPro 2.1, which sends the whole list. An answer that is
//! neither must never be read as "no expenses".

use super::drift::{DATE, add_split, check_with, counts};
use super::splitpro_repayments::{ARYA, Expense, Listing, ME, Scene};
use super::*;
use master_of_coin_backend::services::split_provider::SplitProviderError;

/// More than two pages, so a cursor has to be followed twice.
const NEWER: i64 = 120;

/// Arya's half of a 40.00 dinner on [`DATE`], and 120 newer expenses that push it to the
/// last page. The newer ones are 10.00 each, half of it Arya's, and more than the three days
/// from the dinner in which a sync looks for it.
async fn scene(listing: Listing) -> Scene {
    scene_with(listing, NEWER, chrono::Duration::days(5)).await
}

/// The same dinner with `newer` expenses in the hours after it, where a sync looks too.
pub(super) async fn busy_week(listing: Listing, newer: i64) -> Scene {
    scene_with(listing, newer, chrono::Duration::zero()).await
}

async fn scene_with(listing: Listing, newer: i64, after: chrono::Duration) -> Scene {
    let scene = Scene::new(&[ARYA]).await;
    *scene.splitpro.listing.lock().unwrap() = listing;
    let expense = |amount: i64, date: DateTime<Utc>| Expense {
        paid_by: ME,
        amount,
        people: vec![(ME, amount / 2), (ARYA, -amount / 2)],
        date: date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        deleted: false,
    };
    let day: DateTime<Utc> = DATE.parse().unwrap();
    let later = day + after;
    let mut expenses = vec![expense(4000, day)];
    expenses.extend((1..=newer).map(|i| expense(1000, later + chrono::Duration::minutes(i))));
    *scene.splitpro.expenses.lock().unwrap() = expenses;
    scene
}

#[tokio::test]
async fn test_a_sync_links_a_splitpro_expense_on_the_last_page() {
    for listing in [Listing::Whole, Listing::Pages] {
        let scene = scene(listing).await;
        let before = scene.splitpro.saved();
        let id = add_split(&scene.fx, "-40.00", "20.00");

        let first = scene.fx.service.sync_transaction(id).await.unwrap();
        let second = scene.fx.service.sync_transaction(id).await.unwrap();

        assert_eq!(first["status"], "linked", "{listing:?}: {first}");
        assert_eq!(second["status"], "synced", "{listing:?}: {second}");
        let linked = scene.fx.linked_expense_id(id);
        assert_eq!(linked.as_deref(), Some("expense-0"), "{listing:?}");
        assert_eq!(scene.splitpro.saved(), before, "{listing:?}: nothing sent");
    }
}

#[tokio::test]
async fn test_a_drift_check_reads_every_page_of_splitpro_expenses() {
    for listing in [Listing::Whole, Listing::Pages] {
        let scene = scene(listing).await;
        let id = add_split(&scene.fx, "-40.00", "20.00");
        scene.fx.service.sync_transaction(id).await.unwrap();

        let report = check_with(&scene.fx, vec![scene.provider.clone()]).await;

        assert_eq!(counts(&report), [1, 0, 0, NEWER], "{listing:?}");
    }
}

#[tokio::test]
async fn test_the_balance_check_reads_every_page_of_splitpro_expenses() {
    for listing in [Listing::Whole, Listing::Pages] {
        let scene = scene(listing).await;

        let shared = scene
            .provider
            .get_shared_expenses(&scene.credentials, &ARYA.to_string())
            .await
            .unwrap();

        assert_eq!(shared.len() as i64, NEWER + 1, "{listing:?}");
        let owed: BigDecimal = shared.iter().map(|expense| &expense.amount).sum();
        assert_eq!(owed, dec("620.00"), "{listing:?}: each expense once");
    }
}

/// The expense may well be there, so nothing is created and the failure is on record.
#[tokio::test]
async fn test_a_splitpro_answer_that_cannot_be_read_is_not_an_empty_list() {
    for listing in [Listing::Unknown, Listing::Text, Listing::Stuck] {
        let scene = scene(listing).await;
        let before = scene.splitpro.saved();
        let friend = ARYA.to_string();

        let listed = scene
            .provider
            .get_expenses(&scene.credentials, Some(&friend), None, None, None, None)
            .await
            .map(|page| page.expenses.len());
        let shared = scene
            .provider
            .get_shared_expenses(&scene.credentials, &friend)
            .await
            .map(|expenses| expenses.len());
        for read in [listed, shared] {
            assert!(
                matches!(read, Err(SplitProviderError::InvalidResponse(_))),
                "{listing:?}: {read:?}"
            );
        }

        let person = scene.fx.person_ids[0];
        let id = add_split(&scene.fx, "-40.00", "20.00");
        let result = scene.fx.service.sync_transaction(id).await;

        assert_eq!(scene.splitpro.saved(), before, "{listing:?}: {result:?}");
        let record = record_for(&scene.fx, id, person, scene.fx.provider_id)
            .unwrap_or_else(|| panic!("{listing:?}: no record, got {result:?}"));
        assert_eq!(record.sync_status, "failed", "{listing:?}");
    }
}
