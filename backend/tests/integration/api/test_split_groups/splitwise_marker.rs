//! Expenses MOC creates on Splitwise say so in their notes (#321).
//!
//! The real Splitwise provider talks to a fake Splitwise on localhost that keeps what it
//! was sent, driven through the sync service as a transaction is created and edited.

use super::*;
use axum::{
    Form, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use master_of_coin_backend::services::split_provider::SplitwiseProvider;
use serde_json::Value;
use std::sync::Mutex;

const MARKER: &str = "Added automatically via MOC (an expense automation tool)";

type Fields = HashMap<String, String>;

/// The fake's expenses by id, and the fields of every create and update it got.
#[derive(Default)]
struct Splitwise {
    expenses: Mutex<HashMap<i64, Fields>>,
    creates: Mutex<Vec<Fields>>,
    updates: Mutex<Vec<Fields>>,
    /// Answer 503 when asked for one expense.
    refuse_reads: Mutex<bool>,
}

impl Splitwise {
    fn render(id: i64, fields: &Fields) -> Value {
        let users: Vec<Value> = (0..)
            .map_while(|i| {
                let user_id: i64 = fields
                    .get(&format!("users__{i}__user_id"))?
                    .parse()
                    .unwrap();
                Some(json!({
                    "user": { "id": user_id, "first_name": "U" },
                    "paid_share": fields[&format!("users__{i}__paid_share")],
                    "owed_share": fields[&format!("users__{i}__owed_share")],
                }))
            })
            .collect();
        json!({
            "id": id,
            "description": fields.get("description"),
            "details": fields.get("details"),
            "cost": fields.get("cost"),
            "currency_code": fields.get("currency_code"),
            "date": fields.get("date"),
            "deleted_at": null,
            "users": users,
        })
    }

    async fn create(State(this): State<Arc<Self>>, Form(fields): Form<Fields>) -> Json<Value> {
        let mut expenses = this.expenses.lock().unwrap();
        let id = 5_000_001 + expenses.len() as i64;
        let answer = Self::render(id, &fields);
        this.creates.lock().unwrap().push(fields.clone());
        expenses.insert(id, fields);
        Json(json!({ "expenses": [answer], "errors": {} }))
    }

    /// Like Splitwise: a field that is sent replaces the old one, the rest stay.
    async fn update(
        State(this): State<Arc<Self>>,
        Path(id): Path<i64>,
        Form(fields): Form<Fields>,
    ) -> Json<Value> {
        let mut expenses = this.expenses.lock().unwrap();
        let expense = expenses.get_mut(&id).expect("update of a known expense");
        this.updates.lock().unwrap().push(fields.clone());
        expense.extend(fields);
        Json(json!({ "expenses": [Self::render(id, expense)], "errors": {} }))
    }

    async fn one(
        State(this): State<Arc<Self>>,
        Path(id): Path<i64>,
    ) -> Result<Json<Value>, StatusCode> {
        if *this.refuse_reads.lock().unwrap() {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        let expenses = this.expenses.lock().unwrap();
        let expense = expenses.get(&id).ok_or(StatusCode::NOT_FOUND)?;
        Ok(Json(json!({ "expense": Self::render(id, expense) })))
    }

    async fn all(State(this): State<Arc<Self>>) -> Json<Value> {
        let expenses = this.expenses.lock().unwrap();
        let all: Vec<Value> = expenses
            .iter()
            .map(|(id, e)| Self::render(*id, e))
            .collect();
        Json(json!({ "expenses": all }))
    }

    /// Start it; returns its base URL.
    async fn start(self: &Arc<Self>) -> String {
        let app = Router::new()
            .route("/create_expense", post(Self::create))
            .route("/update_expense/:id", post(Self::update))
            .route("/get_expense/:id", get(Self::one))
            .route("/get_expenses", get(Self::all))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base_url
    }

    /// The `details` of the only expense there is.
    fn details(&self) -> Option<String> {
        let expenses = self.expenses.lock().unwrap();
        assert_eq!(expenses.len(), 1, "one transaction, one expense");
        expenses.values().next().unwrap().get("details").cloned()
    }

    fn last_update(&self) -> Fields {
        let updates = self.updates.lock().unwrap();
        updates.last().expect("an update was sent").clone()
    }
}

/// One transaction split with one person, whose syncs go to the fake.
struct Scene {
    fx: GroupFixture,
    splitwise: Arc<Splitwise>,
    service: SplitSyncService,
    transaction: Uuid,
}

impl Scene {
    async fn new(notes: Option<&str>) -> Self {
        let fx = setup_group_fixture(GroupFixtureOptions::default());
        let splitwise = Arc::new(Splitwise::default());
        let base_url = splitwise.start().await;
        let person = fx.person_ids[0];
        {
            let credentials = json!({ "access_token": "fake", "splitwise_user_id": 900001 });
            let encrypted = encryption::encrypt_credentials(&credentials).unwrap();
            let mut conn = fx.pool.get().unwrap();
            diesel::update(split_providers::table.find(fx.provider_id))
                .set(split_providers::credentials.eq(json!({ "encrypted": encrypted })))
                .execute(&mut conn)
                .unwrap();
            diesel::update(
                person_split_configs::table.filter(person_split_configs::person_id.eq(person)),
            )
            .set(person_split_configs::external_user_id.eq("900002"))
            .execute(&mut conn)
            .unwrap();
        }
        let provider: Arc<dyn SplitProviderImpl> =
            Arc::new(SplitwiseProvider::with_base_url(base_url));
        let service = SplitSyncService::with_providers(
            fx.pool.clone(),
            HashMap::from([(SplitProviderType::Splitwise, provider)]),
        );
        let transaction = fx.add_transaction_with_group(
            "Dinner",
            "-31.20",
            "2026-12-01T12:00:00Z",
            None,
            &[person],
        );
        let scene = Self {
            fx,
            splitwise,
            service,
            transaction,
        };
        scene.set_notes(notes);
        scene
    }

    fn set_notes(&self, notes: Option<&str>) {
        let mut conn = self.fx.pool.get().unwrap();
        diesel::update(transactions::table.find(self.transaction))
            .set(transactions::notes.eq(notes))
            .execute(&mut conn)
            .unwrap();
    }

    fn assert_notes(&self, expected: Option<&str>) {
        let mut conn = self.fx.pool.get().unwrap();
        let notes: Option<String> = transactions::table
            .find(self.transaction)
            .select(transactions::notes)
            .first(&mut conn)
            .unwrap();
        assert_eq!(
            notes.as_deref(),
            expected,
            "MOC's own notes must not change"
        );
    }

    async fn create(&self) {
        self.service
            .sync_transaction(self.transaction)
            .await
            .unwrap();
        assert_eq!(self.splitwise.creates.lock().unwrap().len(), 1);
    }

    /// Push the transaction to its linked expense, as saving an edit does.
    async fn update(&self) -> Fields {
        let before = self.splitwise.updates.lock().unwrap().len();
        self.service.sync_on_update(self.transaction).await.unwrap();
        assert_eq!(self.splitwise.updates.lock().unwrap().len(), before + 1);
        self.splitwise.last_update()
    }
}

#[tokio::test]
async fn test_a_create_with_notes_adds_the_marker_after_them() {
    let scene = Scene::new(Some("Table by the window")).await;

    scene.create().await;

    let sent = scene.splitwise.creates.lock().unwrap()[0].clone();
    assert_eq!(sent["details"], format!("Table by the window\n\n{MARKER}"));
    assert_eq!(sent["description"], "Dinner");
    scene.assert_notes(Some("Table by the window"));
}

#[tokio::test]
async fn test_a_create_without_notes_sends_the_marker_alone() {
    for notes in [None, Some(""), Some("  ")] {
        let scene = Scene::new(notes).await;

        scene.create().await;

        let sent = scene.splitwise.creates.lock().unwrap()[0].clone();
        assert_eq!(sent["details"], MARKER, "notes {notes:?}");
        assert_eq!(sent["description"], "Dinner");
        scene.assert_notes(notes);
    }
}

#[tokio::test]
async fn test_updates_with_notes_keep_exactly_one_marker() {
    let scene = Scene::new(None).await;
    scene.create().await;

    // The second pass finds the marker the first one put back. The last notes hold the
    // marker already, as when someone copies them over from Splitwise.
    let copied = format!("Copied over\n\n{MARKER}");
    for (notes, details) in [
        ("Now with notes", format!("Now with notes\n\n{MARKER}")),
        ("Edited again", format!("Edited again\n\n{MARKER}")),
        (copied.as_str(), copied.clone()),
    ] {
        scene.set_notes(Some(notes));

        let sent = scene.update().await;

        assert_eq!(sent["details"], details);
        assert_eq!(sent["description"], "Dinner");
        scene.assert_notes(Some(notes));
    }
}

/// Emptied notes (#324) go to Splitwise too, and leave the marker alone.
#[tokio::test]
async fn test_an_update_with_emptied_notes_leaves_only_the_marker() {
    let scene = Scene::new(Some("Table by the window")).await;
    scene.create().await;
    scene.set_notes(Some(""));

    let sent = scene.update().await;

    assert_eq!(sent["details"], MARKER);
    scene.assert_notes(Some(""));
}

/// An expense a friend typed in, which MOC only linked, is not MOC's.
#[tokio::test]
async fn test_an_update_of_a_linked_expense_does_not_add_the_marker() {
    let scene = Scene::new(Some("My own words")).await;
    let by_a_friend = [
        ("description", "Dinner"),
        ("details", "Typed in by Arya"),
        ("cost", "31.20"),
        ("currency_code", "EUR"),
        ("date", "2026-12-01T12:00:00Z"),
        ("users__0__user_id", "900001"),
        ("users__0__paid_share", "31.20"),
        ("users__0__owed_share", "15.60"),
        ("users__1__user_id", "900002"),
        ("users__1__paid_share", "0.00"),
        ("users__1__owed_share", "15.60"),
    ];
    let by_a_friend = by_a_friend.map(|(k, v)| (k.to_string(), v.to_string()));
    scene
        .splitwise
        .expenses
        .lock()
        .unwrap()
        .insert(4_000_001, HashMap::from(by_a_friend));
    scene
        .service
        .sync_transaction(scene.transaction)
        .await
        .unwrap();
    assert_eq!(
        scene.fx.linked_expense_id(scene.transaction).as_deref(),
        Some("4000001"),
        "the sync must link the friend's expense, not create one"
    );
    assert!(scene.splitwise.creates.lock().unwrap().is_empty());

    let sent = scene.update().await;

    assert_eq!(sent["details"], "My own words");
    assert_eq!(sent["description"], "Dinner");
    scene.assert_notes(Some("My own words"));
}

#[tokio::test]
async fn test_an_update_without_notes_sends_no_details() {
    let scene = Scene::new(None).await;
    scene.create().await;
    let with_reply = format!("{MARKER}\nArya: thanks!");
    for expense in scene.splitwise.expenses.lock().unwrap().values_mut() {
        expense.insert("details".to_string(), with_reply.clone());
    }

    let sent = scene.update().await;

    assert_eq!(sent.get("details"), None);
    assert_eq!(sent["description"], "Dinner");
    assert_eq!(scene.splitwise.details(), Some(with_reply));
    scene.assert_notes(None);
}

/// Not knowing whether the marker is there, the update must fail and be retried rather
/// than drop it.
#[tokio::test]
async fn test_an_update_that_cannot_read_the_marker_sends_nothing() {
    let scene = Scene::new(None).await;
    scene.create().await;
    scene.set_notes(Some("Now with notes"));
    *scene.splitwise.refuse_reads.lock().unwrap() = true;

    // Whether the caller sees an error is the sync's own rule; the record is what counts.
    let _ = scene.service.sync_on_update(scene.transaction).await;

    assert!(scene.splitwise.updates.lock().unwrap().is_empty());
    assert_eq!(scene.splitwise.details().as_deref(), Some(MARKER));
    let record = record_for(
        &scene.fx,
        scene.transaction,
        scene.fx.person_ids[0],
        scene.fx.provider_id,
    )
    .unwrap();
    assert_eq!(record.sync_status, "failed");

    *scene.splitwise.refuse_reads.lock().unwrap() = false;
    scene.service.retry_failed_sync(record.id).await.unwrap();
    assert_eq!(
        scene.splitwise.details(),
        Some(format!("Now with notes\n\n{MARKER}"))
    );
}
