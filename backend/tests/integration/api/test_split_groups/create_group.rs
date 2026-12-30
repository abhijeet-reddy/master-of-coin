//! Creating a split group's group on a provider (#125).

use super::*;
use axum::{Form, Json, Router, extract::State, routing::post};
use axum_test::{TestResponse, TestServer};
use http::{HeaderName, HeaderValue};
use master_of_coin_backend::services::split_provider::{
    CreateExternalGroup, SplitProviderError, SplitwiseProvider,
};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;

struct Scene {
    fx: GroupFixture,
    server: TestServer,
    token: String,
}

impl Scene {
    /// Two linked people in a split group that no provider has.
    async fn new() -> Self {
        Self::with(GroupFixtureOptions {
            member_count: 2,
            map_group: false,
            ..Default::default()
        })
        .await
    }

    async fn with(options: GroupFixtureOptions) -> Self {
        let fx = setup_group_fixture(options);
        Self {
            server: create_test_server_with_split_sync(fx.service.clone()).await,
            token: fixture_token(&fx),
            fx,
        }
    }

    async fn create(&self, external_writes: Option<&str>) -> TestResponse {
        let path = format!("/api/v1/split-groups/{}/provider-group", self.fx.group_id);
        let bearer = HeaderValue::from_str(&format!("Bearer {}", self.token)).unwrap();
        let mut request = self
            .server
            .post(&path)
            .add_header(http::header::AUTHORIZATION, bearer)
            .json(&json!({"split_provider_id": self.fx.provider_id}));
        if let Some(value) = external_writes {
            request = request.add_header(
                HeaderName::from_static("x-external-writes"),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        request.await
    }

    async fn refused(&self, status: u16, text: &str) {
        let response = self.create(None).await;
        assert_status(&response, status);
        assert!(response.text().contains(text), "{}", response.text());
        assert_eq!(self.linked_to(), None);
    }

    /// The provider group the split group is linked to.
    fn linked_to(&self) -> Option<String> {
        split_group_configs::table
            .filter(split_group_configs::split_group_id.eq(self.fx.group_id))
            .select(split_group_configs::external_group_id)
            .first(&mut self.fx.pool.get().unwrap())
            .optional()
            .unwrap()
    }

    fn name(&self) -> String {
        split_groups::table
            .find(self.fx.group_id)
            .select(split_groups::name)
            .first(&mut self.fx.pool.get().unwrap())
            .unwrap()
    }

    fn sent(&self) -> usize {
        self.fx.stub.created_groups().len()
    }
}

#[tokio::test]
async fn test_a_group_is_listed_then_created_and_linked_once_confirmed() {
    let scene = Scene::new().await;
    let name = scene.name();

    let asked = scene.create(Some("ask")).await;
    assert_status(&asked, 428);
    let asked: Value = extract_json(asked);
    let write = &asked["writes"][0];
    assert_eq!(write["action"], "create_group");
    assert_eq!(
        write["summary"],
        format!("Create the group “{}” on Splitwise", name)
    );
    let note = write["note"].as_str().unwrap();
    assert!(note.contains("Group Member 1") && note.contains("Group Member 2"));
    assert_eq!((scene.sent(), scene.linked_to()), (0, None), "only asked");

    let confirm = asked["confirm_with"].as_str().unwrap();
    let response = scene.create(Some(confirm)).await;
    assert_status(&response, 201);
    let group: Value = extract_json(response);

    let created = scene.fx.stub.created_groups();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].name, name);
    let mut ids: Vec<String> = created[0]
        .members
        .iter()
        .map(|m| m.external_user_id.clone())
        .collect();
    ids.sort();
    let mut expected = scene.fx.member_external_ids.clone();
    expected.sort();
    assert_eq!(ids, expected, "everyone but the owner");
    assert_eq!(scene.linked_to().as_deref(), Some("7000001"));
    assert_eq!(group["config"]["external_group_id"], "7000001");
}

/// A confirmation for something else must not let it through.
#[tokio::test]
async fn test_a_group_that_was_not_confirmed_is_not_created() {
    let scene = Scene::new().await;
    let response = scene.create(Some("confirmed 0011223344556677")).await;
    assert_status(&response, 502);
    assert!(response.text().contains("not on the list you confirmed"));
    assert_eq!((scene.sent(), scene.linked_to()), (0, None));
}

/// A split of the new group goes into it without any other step.
#[tokio::test]
async fn test_an_expense_files_in_the_created_group() {
    let scene = Scene::new().await;
    assert_status(&scene.create(None).await, 201);

    let transaction = scene
        .fx
        .add_group_transaction("Dinner", "-30.00", "2026-12-01T12:00:00Z");
    scene
        .fx
        .service
        .sync_transaction(transaction)
        .await
        .unwrap();

    assert_eq!(scene.fx.stub.created_group_ids(), [Some(7_000_001)]);
}

#[tokio::test]
async fn test_a_group_with_an_unlinked_member_is_refused_by_name() {
    let scene = Scene::with(GroupFixtureOptions {
        member_count: 2,
        unmapped_members: vec![1],
        map_group: false,
        ..Default::default()
    })
    .await;
    scene
        .refused(422, "Link these people to Splitwise first: Group Member 2")
        .await;
    assert_eq!(scene.sent(), 0);
}

#[tokio::test]
async fn test_a_group_of_nobody_is_refused() {
    let scene = Scene::with(GroupFixtureOptions {
        member_count: 0,
        map_group: false,
        ..Default::default()
    })
    .await;
    scene.refused(422, "Add someone").await;
}

#[tokio::test]
async fn test_a_linked_group_is_not_created_again() {
    let scene = Scene::new().await;
    assert_status(&scene.create(None).await, 201);
    let again = scene.create(None).await;
    assert_status(&again, 409);
    assert_eq!(scene.sent(), 1);
}

/// Two clicks, or two tabs, at once.
#[tokio::test]
async fn test_parallel_requests_create_one_group() {
    let scene = Scene::new().await;
    scene.fx.stub.respond_after(Duration::from_millis(200));

    let (a, b) = tokio::join!(scene.create(None), scene.create(None));

    let mut statuses = [a.status_code().as_u16(), b.status_code().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [201, 409]);
    assert_eq!(scene.sent(), 1);
}

#[tokio::test]
async fn test_a_group_the_provider_has_already_is_to_be_linked_instead() {
    let scene = Scene::new().await;
    let member = |id: &String| ExternalGroupMember {
        external_user_id: id.clone(),
        first_name: "A".to_string(),
        last_name: "B".to_string(),
    };
    let mut members: Vec<_> = scene.fx.member_external_ids.iter().map(member).collect();
    members.push(member(&scene.fx.payer_external_id));
    scene.fx.stub.seed_group(ExternalGroup {
        external_group_id: "55".to_string(),
        name: scene.name(),
        members,
    });
    scene.refused(409, "Link to it instead").await;
    assert_eq!(scene.sent(), 0);
}

/// The provider saved it and the answer was lost: it is found, not created twice.
#[tokio::test]
async fn test_a_lost_answer_still_links_the_created_group() {
    let scene = Scene::new().await;
    scene.fx.stub.lose_create_responses(true);

    assert_status(&scene.create(None).await, 201);

    assert_eq!(scene.sent(), 1);
    assert_eq!(scene.linked_to().as_deref(), Some("7000001"));
}

#[tokio::test]
async fn test_a_refused_create_says_why_and_links_nothing() {
    let scene = Scene::new().await;
    scene.fx.stub.fail_creates(Some("unknown user"));
    scene.refused(502, "unknown user").await;
}

#[tokio::test]
async fn test_creating_on_a_provider_without_groups_says_so() {
    let scene = Scene::with(GroupFixtureOptions {
        provider_type: SplitProviderType::SplitPro,
        map_group: false,
        shape: ProviderGroupShape::NotSupported,
        ..Default::default()
    })
    .await;
    scene.refused(400, "not supported for SplitPro").await;
    // A rehearsal must refuse it too, not offer it for confirmation.
    assert_status(&scene.create(Some("ask")).await, 400);
}

#[tokio::test]
async fn test_creating_with_what_belongs_to_another_user_is_refused() {
    let scene = Scene::new().await;
    let other = Scene::new().await;
    for (group, provider) in [
        (other.fx.group_id, scene.fx.provider_id),
        (scene.fx.group_id, other.fx.provider_id),
    ] {
        let response = post_authenticated(
            &scene.server,
            &format!("/api/v1/split-groups/{}/provider-group", group),
            &scene.token,
            &json!({"split_provider_id": provider}),
        )
        .await;
        assert_status(&response, 403);
    }
    assert_eq!(scene.sent() + other.sent(), 0);
}

// ---------------------------------------------------------------------------
// What is sent to Splitwise
// ---------------------------------------------------------------------------

type Sent = Arc<Mutex<Vec<HashMap<String, String>>>>;

/// A Splitwise that answers every `create_group` with `answer`.
async fn splitwise_answering(answer: Value) -> (SplitwiseProvider, Sent) {
    let sent = Sent::default();
    let app = Router::new()
        .route(
            "/create_group",
            post(
                |State(sent): State<Sent>, Form(fields): Form<HashMap<String, String>>| async move {
                    sent.lock().unwrap().push(fields);
                    Json(answer)
                },
            ),
        )
        .with_state(sent.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (SplitwiseProvider::with_base_url(url), sent)
}

fn goa() -> CreateExternalGroup {
    let member = |id: &str| ExternalGroupMember {
        external_user_id: id.to_string(),
        first_name: "Ours".to_string(),
        last_name: String::new(),
    };
    CreateExternalGroup {
        name: "Goa & back".to_string(),
        members: vec![member("12"), member("34")],
    }
}

#[tokio::test]
async fn test_splitwise_gets_the_name_and_the_member_ids() {
    let (splitwise, sent) = splitwise_answering(json!({
        "group": {"id": 77, "name": "Goa & back", "members": [{"id": 1}, {"id": 12}, {"id": 34}]}
    }))
    .await;

    let group = splitwise
        .create_group(&json!({"access_token": "fake"}), goa())
        .await
        .unwrap();

    let fields = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert_eq!(
        *sent.lock().unwrap(),
        [fields(&[
            ("name", "Goa & back"),
            ("users__0__user_id", "12"),
            ("users__1__user_id", "34"),
        ])]
    );
    assert_eq!(group.external_group_id, "77");
    assert_eq!(group.members.len(), 3);
}

/// Splitwise can answer 200 and still refuse, with the reason in either place.
#[tokio::test]
async fn test_splitwise_errors_in_a_successful_answer_are_errors() {
    let errors = json!({"base": ["You cannot add unknown users"]});
    for answer in [
        json!({"errors": errors}),
        json!({"group": {"id": 0, "errors": errors}}),
    ] {
        let (splitwise, _) = splitwise_answering(answer).await;
        let result = splitwise
            .create_group(&json!({"access_token": "fake"}), goa())
            .await;
        assert!(
            matches!(&result, Err(SplitProviderError::ApiError(m)) if m.contains("unknown users")),
            "{:?}",
            result
        );
    }
}
