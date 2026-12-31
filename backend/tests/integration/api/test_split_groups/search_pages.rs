//! A sync looks for the expense in every page of a busy week (#403).
//!
//! An expense it doesn't see is one it creates again, so each search is given more expenses
//! than one page holds, with the one it needs at the end.

use super::drift::{BOTH, DATE, add_debt, add_split, fixture};
use super::splitpro_pages::busy_week;
use super::splitpro_repayments::Listing;
use super::*;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use master_of_coin_backend::schema::split_sync_records;
use master_of_coin_backend::services::split_provider::SplitwiseProvider;
use serde_json::Value;
use std::sync::Mutex;

/// More than the 200 a search asks for at a time.
const OTHERS: usize = 250;

/// Put [`OTHERS`] expenses that differ only in what they cost in front of the only one.
fn bury(fx: &GroupFixture) -> String {
    let wanted = fx.stub.expenses().remove(0);
    fx.stub.take_expense(&wanted.external_expense_id);
    for n in 0..OTHERS {
        let mut other = wanted.clone();
        other.external_expense_id = format!("other-{n}");
        other.cost = "7.77".to_string();
        fx.stub.seed_expense(other);
    }
    let id = wanted.external_expense_id.clone();
    fx.stub.seed_expense(wanted);
    id
}

/// Forget that the transaction was synced, so the next sync has to look for the expense.
fn forget(fx: &GroupFixture, transaction: Uuid) {
    let split = split_id_for(fx, transaction, fx.person_ids[0]);
    diesel::delete(
        split_sync_records::table.filter(split_sync_records::transaction_split_id.eq(split)),
    )
    .execute(&mut fx.pool.get().unwrap())
    .unwrap();
}

/// Sync again and expect the buried expense to be linked, with nothing new created.
async fn assert_links_the_buried_one(fx: &GroupFixture, transaction: Uuid) {
    fx.service.send_split(transaction).await.unwrap();
    let wanted = bury(fx);
    forget(fx, transaction);
    let before = fx.stub.searched_offsets().len();

    let result = fx.service.send_split(transaction).await.unwrap();

    assert_eq!(result["status"], "linked", "{result}");
    assert_eq!(fx.linked_expense_id(transaction), Some(wanted));
    assert_eq!(fx.stub.created_count(), 1, "only the first sync creates");
    assert_eq!(fx.stub.searched_offsets()[before..], [0, 200]);
}

#[tokio::test]
async fn test_a_sync_finds_the_expense_on_a_later_page() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = add_split(&fx, "-40.00", "20.00");
        assert_links_the_buried_one(&fx, id).await;
    }
}

#[tokio::test]
async fn test_a_sync_finds_an_expense_someone_else_paid_on_a_later_page() {
    for provider in BOTH {
        let fx = fixture(provider);
        let shares = [("0.00", "20.00"), ("40.00", "20.00")];
        let id = add_debt(&fx, -20.0, 40.0, Some(&shares)).await;
        assert_links_the_buried_one(&fx, id).await;
    }
}

/// A transaction whose create was saved but got no answer, buried in a busy week.
async fn lost_create(provider: SplitProviderType) -> (GroupFixture, Uuid, String) {
    let fx = fixture(provider);
    let id = add_split(&fx, "-40.00", "20.00");
    fx.stub.lose_create_responses(true);
    fx.service.send_split(id).await.unwrap_err();
    fx.stub.lose_create_responses(false);
    let wanted = bury(&fx);
    (fx, id, wanted)
}

/// The amount is edited after the create was lost, so only the search by what that create
/// sent can find the expense.
#[tokio::test]
async fn test_a_sync_finds_a_lost_create_on_a_later_page() {
    for provider in BOTH {
        let (fx, id, wanted) = lost_create(provider).await;
        diesel::update(transactions::table.find(id))
            .set(transactions::amount.eq(dec("-44.00")))
            .execute(&mut fx.pool.get().unwrap())
            .unwrap();

        fx.service.send_split(id).await.unwrap();

        assert_eq!(fx.linked_expense_id(id), Some(wanted.clone()));
        assert_eq!(fx.stub.created_count(), 1, "{provider}");
        assert_eq!(fx.stub.updated_expense_ids(), [wanted], "{provider}");
    }
}

#[tokio::test]
async fn test_a_delete_finds_a_lost_create_on_a_later_page() {
    for provider in BOTH {
        let (fx, id, wanted) = lost_create(provider).await;

        soft_delete(&fx, id).await.unwrap();

        assert_eq!(fx.stub.deleted_expense_ids(), [wanted], "{provider}");
    }
}

/// Every page is then the first one: the search ends, and an expense read twice is still one.
#[tokio::test]
async fn test_a_search_ends_when_the_provider_ignores_the_offset() {
    let (fx, id, wanted) = lost_create(SplitProviderType::Splitwise).await;
    let mut expenses = fx.stub.expenses();
    expenses.rotate_right(1);
    for expense in expenses {
        fx.stub.take_expense(&expense.external_expense_id);
        fx.stub.seed_expense(expense);
    }
    fx.stub.ignore_offsets();
    let before = fx.stub.searched_offsets().len();

    soft_delete(&fx, id).await.unwrap();

    assert_eq!(fx.stub.searched_offsets()[before..], [0, 200]);
    assert_eq!(fx.stub.deleted_expense_ids(), [wanted]);
}

/// The real SplitPro provider, against a fake one that sends the whole list or pages of it.
#[tokio::test]
async fn test_a_busy_week_on_splitpro_is_searched_to_the_end() {
    for listing in [Listing::Whole, Listing::Pages] {
        let scene = busy_week(listing, OTHERS as i64).await;
        let before = scene.splitpro.saved();
        let id = add_split(&scene.fx, "-40.00", "20.00");

        let result = scene.fx.service.send_split(id).await.unwrap();

        assert_eq!(result["status"], "linked", "{listing:?}: {result}");
        let linked = scene.fx.linked_expense_id(id);
        assert_eq!(linked.as_deref(), Some("expense-0"), "{listing:?}");
        assert_eq!(scene.splitpro.saved(), before, "{listing:?}: nothing sent");
    }
}

/// A Splitwise with a fixed list. It counts the creates it gets and refuses them.
struct Splitwise {
    expenses: Vec<Value>,
    asked: Mutex<Vec<usize>>,
    creates: Mutex<usize>,
    /// Answer 503 from this offset on.
    down_from: usize,
}

impl Splitwise {
    /// Never more than 100 at a time, whatever the limit says.
    async fn page(
        State(this): State<Arc<Self>>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Result<Json<Value>, StatusCode> {
        let offset = query.get("offset").map_or(0, |o| o.parse().unwrap());
        this.asked.lock().unwrap().push(offset);
        if offset >= this.down_from {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        let page: Vec<&Value> = this.expenses.iter().skip(offset).take(100).collect();
        Ok(Json(json!({ "expenses": page })))
    }

    async fn one(State(this): State<Arc<Self>>, Path(id): Path<usize>) -> Json<Value> {
        Json(json!({ "expense": this.expenses[id] }))
    }

    async fn create(State(this): State<Arc<Self>>) -> StatusCode {
        *this.creates.lock().unwrap() += 1;
        StatusCode::BAD_REQUEST
    }

    /// Arya's half of a 40.00 dinner behind [`OTHERS`] cheaper ones, the first 100 of them
    /// deleted, and a transaction for that dinner.
    async fn busy_week(down_from: usize) -> (GroupFixture, Arc<Self>, Uuid) {
        let mut fx = fixture(SplitProviderType::Splitwise);
        let expense = |id: usize| {
            let (cost, half) = match id {
                OTHERS => ("40.0", "20.0"),
                _ => ("10.0", "5.0"),
            };
            json!({
                "id": id, "description": "Dinner", "cost": cost, "currency_code": "EUR",
                "date": DATE, "deleted_at": (id < 100).then_some(DATE),
                "users": [
                    { "user": { "id": 900001 }, "paid_share": cost, "owed_share": half },
                    { "user": { "id": 900002 }, "paid_share": "0.0", "owed_share": half },
                ],
            })
        };
        let this = Arc::new(Self {
            expenses: (0..=OTHERS).map(expense).collect(),
            asked: Mutex::default(),
            creates: Mutex::default(),
            down_from,
        });
        let app = Router::new()
            .route("/get_expenses", get(Self::page))
            .route("/get_expense/:id", get(Self::one))
            .route("/create_expense", post(Self::create))
            .with_state(this.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let credentials = json!({ "access_token": "fake", "splitwise_user_id": 900001 });
        let encrypted = encryption::encrypt_credentials(&credentials).unwrap();
        {
            let mut conn = fx.pool.get().unwrap();
            diesel::update(split_providers::table.find(fx.provider_id))
                .set(split_providers::credentials.eq(json!({ "encrypted": encrypted })))
                .execute(&mut conn)
                .unwrap();
            diesel::update(
                person_split_configs::table
                    .filter(person_split_configs::person_id.eq(fx.person_ids[0])),
            )
            .set(person_split_configs::external_user_id.eq("900002"))
            .execute(&mut conn)
            .unwrap();
        }
        let provider: Arc<dyn SplitProviderImpl> =
            Arc::new(SplitwiseProvider::with_base_url(base_url));
        fx.service = SplitSyncService::with_providers(
            fx.pool.clone(),
            HashMap::from([(SplitProviderType::Splitwise, provider)]),
        );
        let id = add_split(&fx, "-40.00", "20.00");
        (fx, this, id)
    }
}

/// Splitwise lists deleted expenses too, and may send fewer than it was asked for.
#[tokio::test]
async fn test_a_busy_week_on_splitwise_is_searched_to_the_end() {
    let (fx, splitwise, id) = Splitwise::busy_week(usize::MAX).await;

    let result = fx.service.send_split(id).await.unwrap();

    assert_eq!(result["status"], "linked", "{result}");
    assert_eq!(fx.linked_expense_id(id), Some(OTHERS.to_string()));
    assert_eq!(*splitwise.creates.lock().unwrap(), 0);
    assert_eq!(*splitwise.asked.lock().unwrap(), [0, 100, 200, 251]);
}

/// The expense may be on the page that could not be read, so nothing is created.
#[tokio::test]
async fn test_a_search_that_fails_halfway_creates_nothing() {
    let (fx, splitwise, id) = Splitwise::busy_week(200).await;

    fx.service.send_split(id).await.unwrap_err();

    assert_eq!(*splitwise.asked.lock().unwrap(), [0, 100, 200]);
    assert_eq!(*splitwise.creates.lock().unwrap(), 0);
    let record = record_for(&fx, id, fx.person_ids[0], fx.provider_id).unwrap();
    assert_eq!(record.sync_status, "failed");
}
