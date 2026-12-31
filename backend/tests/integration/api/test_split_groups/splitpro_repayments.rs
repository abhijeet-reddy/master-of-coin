//! A payment that covers several people on SplitPro (#370).
//!
//! The real SplitPro provider talks to a fake one on localhost that keeps SplitPro's own
//! rules: what it accepts, that a friend's list names only the user and that friend, and how
//! it works out a balance.

use super::drift::{DATE, check_with, counts, fixture};
use super::repayments::{add_repayment, amount_of};
use super::*;
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use master_of_coin_backend::services::split_provider::SplitProProvider;
use serde_json::Value;
use std::sync::Mutex;

pub(super) const ME: i64 = 900001;
pub(super) const ARYA: i64 = 900002;
const BRAN: i64 = 900003;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Expense {
    pub(super) paid_by: i64,
    pub(super) amount: i64,
    /// What each person gets back, in cents. Negative when they owe it.
    pub(super) people: Vec<(i64, i64)>,
    pub(super) date: String,
    pub(super) deleted: bool,
}

/// How a friend's expenses are answered.
#[derive(Clone, Copy, Debug)]
pub(super) enum Listing {
    /// SplitPro 2.1: all of them, in a list.
    Whole,
    /// SplitPro 2.2: `{ items, nextCursor }`, 50 at a time.
    Pages,
    /// Neither: an object without `items`.
    Unknown,
    /// Neither: not even an object.
    Text,
    /// Pages whose cursor never moves on.
    Stuck,
}

/// The expenses are never removed: the id of one is its place in the list.
pub(super) struct SplitPro {
    friends: Vec<i64>,
    pub(super) expenses: Mutex<Vec<Expense>>,
    pub(super) listing: Mutex<Listing>,
}

type Answer = Result<Json<Value>, (StatusCode, String)>;

fn answer(data: Value) -> Answer {
    Ok(Json(json!({ "result": { "data": { "json": data } } })))
}

fn cents(value: &Value) -> i64 {
    value.as_str().unwrap().parse().unwrap()
}

/// SplitPro's `refineExpense`.
fn refusal(expense: &Expense) -> Option<&'static str> {
    if expense.people.iter().map(|(_, amount)| amount).sum::<i64>() != 0 {
        return Some("Participant balances must sum to zero");
    }
    let sign = expense.amount.signum();
    let fits = expense.people.iter().all(|(id, amount)| {
        let share = if *id == expense.paid_by {
            expense.amount - amount
        } else {
            -amount
        };
        (0..=expense.amount * sign).contains(&(share * sign))
    });
    (!fits).then_some("Participant shares do not match the expense amount")
}

impl SplitPro {
    async fn start(friends: &[i64]) -> (Arc<Self>, String) {
        let this = Arc::new(Self {
            friends: friends.to_vec(),
            expenses: Mutex::default(),
            listing: Mutex::new(Listing::Whole),
        });
        let app = Router::new()
            .route("/api/trpc/user.getFriends", get(Self::friends))
            .route(
                "/api/trpc/expense.getExpensesWithFriend",
                get(Self::with_friend),
            )
            .route("/api/trpc/expense.getExpenseDetails", get(Self::details))
            .route("/api/trpc/expense.addOrEditExpense", post(Self::save))
            .route("/api/trpc/expense.deleteExpense", post(Self::delete))
            .with_state(this.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (this, base_url)
    }

    fn render(id: usize, expense: &Expense, only: Option<[i64; 2]>) -> Value {
        let people: Vec<Value> = expense
            .people
            .iter()
            .filter(|(id, _)| only.is_none_or(|only| only.contains(id)))
            .map(|(id, amount)| json!({ "userId": id, "amount": amount.to_string() }))
            .collect();
        json!({
            "id": format!("expense-{id}"),
            "name": "Payback",
            "paidBy": expense.paid_by,
            "amount": expense.amount.to_string(),
            "currency": "EUR",
            "expenseDate": expense.date,
            "expenseParticipants": people,
            "deletedAt": expense.deleted.then_some(DATE),
            "deletedBy": expense.deleted.then_some(ME),
        })
    }

    fn place(id: &Value) -> usize {
        let id = id.as_str().unwrap().strip_prefix("expense-").unwrap();
        id.parse().unwrap()
    }

    fn input(query: &HashMap<String, String>) -> Value {
        serde_json::from_str::<Value>(&query["input"]).unwrap()["json"].clone()
    }

    async fn friends(State(this): State<Arc<Self>>) -> Answer {
        answer(this.friends.iter().map(|id| json!({ "id": id })).collect())
    }

    async fn with_friend(
        State(this): State<Arc<Self>>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Answer {
        let input = Self::input(&query);
        let friend = input["friendId"].as_i64().unwrap();
        let expenses = this.expenses.lock().unwrap();
        let shared = expenses.iter().enumerate().filter(|(_, expense)| {
            let has = |id| expense.people.iter().any(|p| p.0 == id && p.1 != 0);
            !expense.deleted && has(ME) && has(friend) && [ME, friend].contains(&expense.paid_by)
        });
        let mut listed: Vec<Value> = shared
            .map(|(id, expense)| Self::render(id, expense, Some([ME, friend])))
            .collect();
        // Newest first, as SplitPro sorts them
        listed.sort_by_key(|e| std::cmp::Reverse(e["expenseDate"].as_str().map(str::to_string)));

        let cursor_of =
            |expense: &Value| json!({ "date": expense["expenseDate"], "id": expense["id"] });
        match *this.listing.lock().unwrap() {
            Listing::Whole => answer(listed.into()),
            Listing::Unknown => answer(json!({ "expenses": listed })),
            Listing::Text => answer(json!("expenses")),
            Listing::Stuck => answer(json!({
                "items": listed,
                "nextCursor": { "date": DATE, "id": "expense-0" },
            })),
            Listing::Pages => {
                let after = listed.iter().position(|e| cursor_of(e) == input["cursor"]);
                let rest = listed.split_off(after.map_or(0, |last| last + 1));
                let items = &rest[..rest.len().min(50)];
                let more = rest.len() > items.len();
                let next = items.last().filter(|_| more).map(cursor_of);
                answer(json!({ "items": items, "nextCursor": next }))
            }
        }
    }

    async fn details(
        State(this): State<Arc<Self>>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Answer {
        let id = Self::place(&Self::input(&query)["expenseId"]);
        answer(Self::render(id, &this.expenses.lock().unwrap()[id], None))
    }

    async fn save(State(this): State<Arc<Self>>, Json(body): Json<Value>) -> Answer {
        let sent = &body["json"];
        let expense = Expense {
            paid_by: sent["paidBy"].as_i64().unwrap(),
            amount: cents(&sent["amount"]),
            people: sent["participants"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (p["userId"].as_i64().unwrap(), cents(&p["amount"])))
                .collect(),
            date: sent["expenseDate"].as_str().unwrap().to_string(),
            deleted: false,
        };
        if let Some(reason) = refusal(&expense) {
            return Err((StatusCode::BAD_REQUEST, reason.to_string()));
        }
        let mut expenses = this.expenses.lock().unwrap();
        let id = if sent["expenseId"].is_string() {
            let id = Self::place(&sent["expenseId"]);
            expenses[id] = expense;
            id
        } else {
            expenses.push(expense);
            expenses.len() - 1
        };
        answer(json!([{ "id": format!("expense-{id}") }]))
    }

    async fn delete(State(this): State<Arc<Self>>, Json(body): Json<Value>) -> Answer {
        let id = Self::place(&body["json"]["expenseId"]);
        this.expenses.lock().unwrap()[id].deleted = true;
        answer(Value::Null)
    }

    /// What Arya and Bran owe the user, in cents, as SplitPro's `BalanceView` adds it up.
    fn balances(&self) -> [i64; 2] {
        let expenses = self.expenses.lock().unwrap();
        [ARYA, BRAN].map(|friend| {
            expenses
                .iter()
                .filter(|expense| !expense.deleted)
                .map(|expense| {
                    let gets = |id| {
                        let person = expense.people.iter().find(|p| p.0 == id);
                        person.map_or(0, |p| p.1)
                    };
                    match expense.paid_by {
                        ME => -gets(friend),
                        payer if payer == friend => gets(ME),
                        _ => 0,
                    }
                })
                .sum()
        })
    }

    pub(super) fn saved(&self) -> Vec<Expense> {
        self.expenses.lock().unwrap().clone()
    }
}

/// A user whose Arya and Bran are on the fake SplitPro.
pub(super) struct Scene {
    pub(super) fx: GroupFixture,
    pub(super) splitpro: Arc<SplitPro>,
    pub(super) provider: Arc<dyn SplitProviderImpl>,
    pub(super) credentials: Value,
}

impl Scene {
    pub(super) async fn new(friends: &[i64]) -> Self {
        let mut fx = fixture(SplitProviderType::SplitPro);
        let (splitpro, base_url) = SplitPro::start(friends).await;
        let credentials = json!({
            "base_url": base_url,
            "session_token": "stub-token",
            "splitpro_user_id": ME,
        });
        let encrypted = encryption::encrypt_credentials(&credentials).unwrap();
        let mut conn = fx.pool.get().unwrap();
        diesel::update(split_providers::table.find(fx.provider_id))
            .set(split_providers::credentials.eq(json!({ "encrypted": encrypted })))
            .execute(&mut conn)
            .unwrap();
        for (person, id) in fx.person_ids.iter().zip([ARYA, BRAN]) {
            diesel::update(
                person_split_configs::table.filter(person_split_configs::person_id.eq(person)),
            )
            .set(person_split_configs::external_user_id.eq(id.to_string()))
            .execute(&mut conn)
            .unwrap();
        }
        let provider: Arc<dyn SplitProviderImpl> =
            Arc::new(SplitProProvider::new(reqwest::Client::new()));
        fx.service = SplitSyncService::with_providers(
            fx.pool.clone(),
            HashMap::from([(SplitProviderType::SplitPro, provider.clone())]),
        );
        Self {
            fx,
            splitpro,
            provider,
            credentials,
        }
    }

    /// 60.00 that came in: 20.00 from Arya and 40.00 from Bran.
    fn add_payment(&self) -> Uuid {
        let people = &self.fx.person_ids;
        add_repayment(
            &self.fx,
            "60.00",
            &[(people[0], "20.00"), (people[1], "40.00")],
        )
    }

    async fn edit(&self, id: Uuid, splits: &[(usize, f64)]) {
        let splits = splits
            .iter()
            .map(|(i, amount)| json!({ "person_id": self.fx.person_ids[*i], "amount": amount }))
            .collect();
        put_splits(&self.fx, id, splits).await.unwrap();
        self.fx.service.sync_on_update(id).await.unwrap();
    }

    /// The drift check, a second sync and a pull all find nothing to do.
    async fn assert_settled(&self, id: Uuid) {
        let fx = &self.fx;
        let report = check_with(fx, vec![self.provider.clone()]).await;
        assert_eq!(counts(&report), [1, 0, 0, 0], "{:?}", report.drifted);
        let again = fx.service.send_split(id).await.unwrap();
        assert_eq!(again["status"], "synced", "{again}");

        let stored = || (amount_of(fx, id), stored_splits(&fx.pool, id));
        let before = stored();
        let expense_id = fx.linked_expense_id(id).unwrap();
        fx.service
            .resolve_mismatch(id, &expense_id, "pull")
            .await
            .unwrap();
        assert_eq!(stored(), before);
    }
}

#[tokio::test]
async fn test_splitpro_takes_a_payment_for_two_people_as_one_expense() {
    let scene = Scene::new(&[ARYA, BRAN]).await;
    let id = scene.add_payment();

    let result = scene.fx.service.send_split(id).await.unwrap();

    assert_eq!(result["status"], "created", "{result}");
    let mut saved = scene.splitpro.saved();
    assert_eq!(saved.len(), 1);
    let mut expense = saved.remove(0);
    expense.people.sort();
    // Money the user received, not a bill: that is what the minus says on SplitPro.
    assert_eq!((expense.paid_by, expense.amount), (ME, -6000));
    assert_eq!(expense.people, [(ME, -6000), (ARYA, 2000), (BRAN, 4000)]);
    assert_eq!(scene.splitpro.balances(), [-2000, -4000]);
    scene.assert_settled(id).await;
}

#[tokio::test]
async fn test_editing_deleting_and_restoring_a_payment_keeps_splitpro_balances_right() {
    let scene = Scene::new(&[ARYA, BRAN]).await;
    let id = scene.add_payment();
    scene.fx.service.send_split(id).await.unwrap();

    // Down to one person the expense has one payer again, and then two once more.
    for (splits, balances) in [
        (vec![(0, 12.5), (1, 30.0)], [-1250, -3000]),
        (vec![(1, 60.0)], [0, -6000]),
        (vec![(0, 25.0), (1, 35.0)], [-2500, -3500]),
    ] {
        scene.edit(id, &splits).await;
        assert_eq!(scene.splitpro.balances(), balances);
        assert_eq!(scene.splitpro.saved().len(), 1, "the same expense");
        scene.assert_settled(id).await;
    }

    soft_delete(&scene.fx, id).await.unwrap();
    assert_eq!(scene.splitpro.balances(), [0, 0]);

    restore(&scene.fx, id).await.unwrap();
    assert_eq!(
        scene.splitpro.balances(),
        [0, 0],
        "a new one is asked about"
    );
    scene.fx.service.send_split(id).await.unwrap();
    assert_eq!(scene.splitpro.balances(), [-2500, -3500]);
    scene.assert_settled(id).await;
}

/// A friend's list leaves the others out, so their shares looked missing. Bran isn't on the
/// user's friends list the second time, so only the expense itself names him.
#[tokio::test]
async fn test_a_drift_check_sees_everyone_on_a_splitpro_expense() {
    for friends in [&[ARYA, BRAN][..], &[ARYA]] {
        let scene = Scene::new(friends).await;
        let id = scene.fx.add_transaction_with_group(
            "Dinner",
            "-90.00",
            DATE,
            None,
            &scene.fx.person_ids[..2],
        );

        scene.fx.service.send_split(id).await.unwrap();

        assert_eq!(scene.splitpro.balances(), [3000, 3000]);
        scene.assert_settled(id).await;
    }
}

/// 60.00 received and shared by all three, as someone enters it on SplitPro. The user's own
/// 20.00 is between nobody, as in a payment here that is only partly a repayment.
#[tokio::test]
async fn test_a_sync_links_money_received_that_was_entered_on_splitpro() {
    let scene = Scene::new(&[ARYA, BRAN]).await;
    scene.splitpro.expenses.lock().unwrap().push(Expense {
        paid_by: ME,
        amount: -6000,
        people: vec![(ME, -4000), (ARYA, 2000), (BRAN, 2000)],
        date: DATE.to_string(),
        deleted: false,
    });
    let people = &scene.fx.person_ids;
    let id = add_repayment(
        &scene.fx,
        "60.00",
        &[(people[0], "20.00"), (people[1], "20.00")],
    );

    let result = scene.fx.service.send_split(id).await.unwrap();

    assert_eq!(result["status"], "linked", "{result}");
    assert_eq!(scene.splitpro.saved().len(), 1);
    scene.assert_settled(id).await;
}
