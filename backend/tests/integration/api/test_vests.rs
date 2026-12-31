//! Vesting schedules (part 2 of #379).

use super::test_unit_accounts::{Fixture, days_ago, error_of, stock, today};
use super::v2_helpers::*;
use crate::common::*;
use axum_test::TestResponse;
use chrono::Days;
use diesel::prelude::*;
use master_of_coin_backend::schema::vests;
use serde_json::{Value, json};
use uuid::Uuid;

impl Fixture {
    async fn schedule(&self, holding: &str, vests: Value) -> TestResponse {
        self.put(
            &format!("/holdings/{holding}/vests"),
            json!({ "vests": vests }),
        )
        .await
    }

    async fn answer(&self, vest: &str, body: Value) -> TestResponse {
        self.post(&format!("/vests/{vest}/answer"), body).await
    }

    /// 10 units at 50.00, 25.00 cash, and vests of 20 units on these days.
    async fn with_vests(&self, days: &[u64]) -> (String, String, Vec<String>) {
        let id = self.ten_units().await;
        let holding = self.holding_id(&id).await;
        let wanted: Vec<Value> = days
            .iter()
            .map(|back| json!({"day": days_ago(*back).to_string(), "units": "20", "grant_name": "Grant 2025"}))
            .collect();
        let response = self.schedule(&holding, json!(wanted)).await;
        assert_status(&response, 200);
        let view: Value = extract_json(response);
        let vests = view["vests"].as_array().unwrap();
        let ids = vests.iter().map(|v| str_of(v, "id").to_string()).collect();
        (id, holding, ids)
    }
}

#[tokio::test]
async fn test_unvested_units_are_listed_and_in_no_balance() {
    let f = Fixture::new("unvested").await;
    let (id, holding, _) = f.with_vests(&[0]).await;
    let soon = (today() + Days::new(40)).to_string();
    let existing = f.holdings(&id).await["vests"][0].clone();
    let response = f
        .schedule(&holding, json!([existing, {"day": soon, "units": "25"}]))
        .await;
    assert_status(&response, 200);

    let view = f.holdings(&id).await;
    assert_eq!(view["vests"].as_array().unwrap().len(), 2);
    assert_eq!(view["vests"][0]["due"], true);
    assert_eq!(str_of(&view["vests"][0], "grant_name"), "Grant 2025");
    assert_eq!(view["vests"][1]["due"], false);
    assert_eq!(str_of(&view["vests"][1], "units"), "25");
    assert_eq!(str_of(&view, "total"), "525.00");
    assert_eq!(str_of(&view["holdings"][0], "units"), "10");
    assert_eq!(f.balance(&id).await, 525.0);
    let net_worth = f.get("/analytics/net-worth").await;
    assert_eq!(dec(&net_worth, "total"), dec_str("525"));
}

#[tokio::test]
async fn test_confirming_11_of_20_adds_11_once() {
    let f = Fixture::new("confirm").await;
    let (id, _, vests) = f.with_vests(&[5]).await;
    assert_eq!(f.get("/vests/due").await.as_array().unwrap().len(), 1);
    let figures = f.analytics().await;

    // The cash is what is in the account now: 40.00, not 25.00 + 40.00.
    let body = json!({"answer": "RECEIVED", "units": "11", "cash": "40.00"});
    let confirmed = f.answer(&vests[0], body.clone()).await;
    assert_status(&confirmed, 200);
    let view: Value = extract_json(confirmed);
    assert_eq!(str_of(&view["holdings"][0], "units"), "21");
    assert_eq!(str_of(&view, "cash"), "40.00");
    assert_eq!(str_of(&view, "total"), "1090.00");
    assert_eq!(view["vests"], json!([]), "all 20 left unvested");
    let change = &view["changes"][0];
    assert_eq!(str_of(change, "kind"), "VEST");
    assert_eq!(str_of(change, "day"), today().to_string());
    assert_eq!(str_of(change, "units"), "11");
    assert_eq!(str_of(change, "cash_amount"), "15.00");
    assert_eq!(str_of(change, "note"), "11 of 20 received");

    for again in [
        body,
        json!({"answer": "NOT_VESTED"}),
        json!({"answer": "RECEIVED", "units": "20", "cash": "99"}),
    ] {
        let refused = f.answer(&vests[0], again).await;
        assert_status(&refused, 409);
        assert!(error_of(refused).contains("already answered"));
    }
    assert_eq!(f.balance(&id).await, 1090.0);
    assert_eq!(f.get("/vests/due").await, json!([]));
    assert_eq!(f.transactions().await, 0);
    assert_eq!(f.analytics().await, figures, "no income or spending");
}

#[tokio::test]
async fn test_a_double_click_adds_the_units_once() {
    let f = Fixture::new("double").await;
    let (id, _, vests) = f.with_vests(&[1]).await;
    let body = json!({"answer": "RECEIVED", "units": "11", "cash": "40"});
    let (a, b) = tokio::join!(
        f.answer(&vests[0], body.clone()),
        f.answer(&vests[0], body.clone())
    );
    let mut statuses = [a.status_code().as_u16(), b.status_code().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    assert_eq!(f.balance(&id).await, 21.0 * 50.0 + 40.0);
}

#[tokio::test]
async fn test_cash_left_out_stays_and_units_stay_when_cash_is_wrong() {
    let f = Fixture::new("vestcash").await;
    let (id, _, vests) = f.with_vests(&[3, 2]).await;
    let kept = f
        .answer(&vests[0], json!({"answer": "RECEIVED", "units": "12"}))
        .await;
    assert_status(&kept, 200);
    assert_eq!(str_of(&extract_json::<Value>(kept), "cash"), "25.00");

    for bad in [
        json!({"answer": "RECEIVED", "units": "12", "cash": "-1"}),
        json!({"answer": "RECEIVED", "units": "12", "cash": "1.005"}),
        json!({"answer": "RECEIVED", "units": "0"}),
        json!({"answer": "RECEIVED", "units": "20.5"}),
    ] {
        assert_status(&f.answer(&vests[1], bad).await, 422);
    }
    let view = f.holdings(&id).await;
    assert_eq!(str_of(&view["holdings"][0], "units"), "22");
    assert_eq!(view["vests"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_units_and_the_answer_are_stored_together() {
    let f = Fixture::new("together").await;
    let (id, _, vests) = f.with_vests(&[1]).await;
    let failure = InjectedWriteFailure::new(
        &get_test_db_pool(),
        "UPDATE",
        "vests",
        &format!("OLD.id = '{}'", vests[0]),
    );
    let body = json!({"answer": "RECEIVED", "units": "11", "cash": "40"});
    assert_status(&f.answer(&vests[0], body.clone()).await, 500);
    drop(failure);
    assert_eq!(f.balance(&id).await, 525.0);
    assert_status(&f.answer(&vests[0], body).await, 200);
    assert_eq!(f.balance(&id).await, 1090.0);
}

#[tokio::test]
async fn test_not_yet_asks_again_on_the_chosen_day() {
    let f = Fixture::new("notyet").await;
    let (id, _, vests) = f.with_vests(&[2]).await;
    let later = today() + Days::new(7);
    assert_status(
        &f.answer(
            &vests[0],
            json!({"answer": "NOT_YET", "ask_again_on": today().to_string()}),
        )
        .await,
        422,
    );
    let response = f
        .answer(
            &vests[0],
            json!({"answer": "NOT_YET", "ask_again_on": later.to_string()}),
        )
        .await;
    assert_status(&response, 200);
    let view: Value = extract_json(response);
    assert_eq!(view["vests"][0]["due"], false);
    assert_eq!(str_of(&view["vests"][0], "ask_again_on"), later.to_string());
    assert_eq!(f.get("/vests/due").await, json!([]));
    assert_eq!(f.balance(&id).await, 525.0);

    // The day has come.
    diesel::update(vests::table.find(Uuid::parse_str(&vests[0]).unwrap()))
        .set(vests::ask_again_on.eq(today()))
        .execute(&mut get_test_db_pool().get().unwrap())
        .unwrap();
    assert_eq!(f.get("/vests/due").await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn test_didnt_vest_only_removes_the_units() {
    let f = Fixture::new("never").await;
    let (id, _, vests) = f.with_vests(&[2]).await;
    let response = f.answer(&vests[0], json!({"answer": "NOT_VESTED"})).await;
    assert_status(&response, 200);
    let view: Value = extract_json(response);
    assert_eq!(view["vests"], json!([]));
    assert_eq!(str_of(&view, "total"), "525.00");
    assert_eq!(f.balance(&id).await, 525.0);
}

#[tokio::test]
async fn test_missed_vests_are_listed_apart_oldest_first() {
    let f = Fixture::new("missed").await;
    let (id, _, _) = f.with_vests(&[10, 40]).await;
    let due = f.get("/vests/due").await;
    let days: Vec<&str> = due
        .as_array()
        .unwrap()
        .iter()
        .map(|v| str_of(v, "day"))
        .collect();
    assert_eq!(days, [days_ago(40).to_string(), days_ago(10).to_string()]);
    assert_eq!(str_of(&due[0], "account_id"), id);
    assert_eq!(str_of(&due[0], "account_name"), "Share plan");
    assert_eq!(str_of(&due[0], "symbol"), "NWND");
    assert_eq!(str_of(&due[0], "cash"), "25.00");

    assert_status(
        &f.post(&format!("/accounts/{id}/archive"), json!({})).await,
        200,
    );
    assert_eq!(f.get("/vests/due").await, json!([]));
}

#[tokio::test]
async fn test_the_schedule_can_be_edited_and_never_overwrites_an_answer() {
    let f = Fixture::new("edit").await;
    let (id, holding, vests) = f.with_vests(&[30, 5]).await;
    let coming = (today() + Days::new(90)).to_string();
    // Keep the second with new figures, drop the first, add one.
    let response = f
        .schedule(
            &holding,
            json!([{"id": vests[1], "day": days_ago(4).to_string(), "units": "18.5"},
                   {"day": coming, "units": "25", "grant_name": "  "}]),
        )
        .await;
    assert_status(&response, 200);
    let view: Value = extract_json(response);
    let listed = view["vests"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(str_of(&listed[0], "id"), vests[1]);
    assert_eq!(str_of(&listed[0], "units"), "18.5");
    assert_eq!(listed[1]["grant_name"], Value::Null);

    // Answered in another window while the schedule was open.
    assert_status(
        &f.answer(&vests[1], json!({"answer": "RECEIVED", "units": "11"}))
            .await,
        200,
    );
    let stale = f
        .schedule(
            &holding,
            json!([{"id": vests[1], "day": days_ago(4).to_string(), "units": "18.5"}]),
        )
        .await;
    assert_status(&stale, 409);
    let view = f.holdings(&id).await;
    assert_eq!(
        view["vests"].as_array().unwrap().len(),
        1,
        "a refused save removes nothing"
    );
    assert_eq!(str_of(&view["holdings"][0], "units"), "21");

    for bad in [
        json!([{"day": coming, "units": "0"}]),
        json!([{"day": "2099-01-01", "units": "1"}]),
        json!([{"day": coming, "units": "1", "grant_name": "é".repeat(101)}]),
    ] {
        assert_status(&f.schedule(&holding, bad).await, 422);
    }
    let future = str_of(&view["vests"][0], "id");
    let early = f
        .answer(future, json!({"answer": "RECEIVED", "units": "1"}))
        .await;
    assert_status(&early, 422);
}

#[tokio::test]
async fn test_a_grant_of_which_nothing_has_vested_yet() {
    let f = Fixture::new("zero").await;
    let id = f.account(json!([stock("NWND", "0", "EUR")]), "0").await;
    assert_eq!(f.balance(&id).await, 0.0);
    let holding = f.holding_id(&id).await;
    let response = f
        .schedule(
            &holding,
            json!([{"day": today().to_string(), "units": "20"}]),
        )
        .await;
    let view: Value = extract_json(response);
    assert_eq!(str_of(&view["holdings"][0], "units"), "0");
    let vest = str_of(&view["vests"][0], "id").to_string();
    assert_status(
        &f.answer(
            &vest,
            json!({"answer": "RECEIVED", "units": "11", "cash": "3.20"}),
        )
        .await,
        200,
    );
    assert_eq!(f.balance(&id).await, 553.2);

    // Sold out and nothing to come: the row goes, its history stays.
    let sold = f
        .change(
            &id,
            json!({"kind": "SELL", "holding_id": holding, "units": "11", "day": today().to_string()}),
        )
        .await;
    let view: Value = extract_json(sold);
    assert_eq!(view["holdings"], json!([]));
    assert_eq!(view["changes"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn test_leaving_units_ends_the_schedule() {
    let f = Fixture::new("leave").await;
    let (id, _, vests) = f.with_vests(&[1]).await;
    let switched = f
        .put(
            &format!("/accounts/{id}/value-method"),
            json!({"method": "LEDGER"}),
        )
        .await;
    assert_eq!(extract_json::<Value>(switched)["vests"], json!([]));
    assert_eq!(f.get("/vests/due").await, json!([]));
    let refused = f
        .answer(&vests[0], json!({"answer": "RECEIVED", "units": "11"}))
        .await;
    assert_status(&refused, 422);
    assert_eq!(f.balance(&id).await, 525.0);
}

#[tokio::test]
async fn test_another_users_schedule_is_not_found() {
    let f = Fixture::new("vestowner").await;
    let (id, holding, vests) = f.with_vests(&[1]).await;
    let other = new_user(&f.server, "vestother").await;
    let token = other.token();
    let path = format!("/api/v1/vests/{}/answer", vests[0]);
    let body = json!({"answer": "RECEIVED", "units": "20"});
    assert_status(
        &post_authenticated(&f.server, &path, token, &body).await,
        404,
    );
    let path = format!("/api/v1/holdings/{holding}/vests");
    assert_status(
        &put_authenticated(&f.server, &path, token, &json!({"vests": []})).await,
        404,
    );
    let due = get_authenticated(&f.server, "/api/v1/vests/due", token).await;
    assert_eq!(extract_json::<Value>(due), json!([]));
    assert_eq!(f.holdings(&id).await["vests"].as_array().unwrap().len(), 1);
}
