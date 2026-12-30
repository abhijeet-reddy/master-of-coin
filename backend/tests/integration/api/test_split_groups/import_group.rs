//! Creating a split group from a provider group (#326).

use super::*;
use axum_test::{TestResponse, TestServer};
use master_of_coin_backend::schema::people;
use serde_json::Value;

/// In every provider group the fixture shapes `WithStranger`.
const STRANGER: &str = "999999";

struct Scene {
    fx: GroupFixture,
    server: TestServer,
    token: String,
}

impl Scene {
    /// Two people, the second not linked to anyone, and a provider group with both of
    /// them, the owner and a stranger. No split group is linked to it.
    async fn new() -> Self {
        Self::with(GroupFixtureOptions {
            member_count: 2,
            unmapped_members: vec![1],
            map_group: false,
            shape: ProviderGroupShape::WithStranger,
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

    /// The members as a user would settle them: the first two linked, the stranger new.
    fn members(&self) -> Vec<Value> {
        let ids = &self.fx.member_external_ids;
        vec![
            link(&ids[0], self.fx.person_ids[0]),
            link(&ids[1], self.fx.person_ids[1]),
            json!({"external_user_id": STRANGER, "action": "create", "name": "Someone Else"}),
        ]
    }

    async fn import(&self, name: &str, members: Vec<Value>) -> TestResponse {
        let body = json!({
            "split_provider_id": self.fx.provider_id,
            "external_group_id": EXTERNAL_GROUP_ID,
            "name": name,
            "members": members,
        });
        post_authenticated(
            &self.server,
            "/api/v1/split-groups/import",
            &self.token,
            &body,
        )
        .await
    }

    /// The import is refused with `status` and a message holding `text`, and saved nothing.
    async fn refused(&self, name: &str, members: Vec<Value>, status: u16, text: &str) {
        let before = self.saved();
        let response = self.import(name, members).await;
        assert_status(&response, status);
        assert!(response.text().contains(text), "{}", response.text());
        assert_eq!(self.saved(), before, "a refused import saves nothing");
    }

    /// How many people, links, groups and group links the user has.
    fn saved(&self) -> [i64; 4] {
        let conn = &mut self.fx.pool.get().unwrap();
        [
            people::table
                .filter(people::user_id.eq(self.fx.user_id))
                .count()
                .get_result(conn)
                .unwrap(),
            person_split_configs::table
                .filter(person_split_configs::split_provider_id.eq(self.fx.provider_id))
                .count()
                .get_result(conn)
                .unwrap(),
            split_groups::table
                .filter(split_groups::user_id.eq(self.fx.user_id))
                .count()
                .get_result(conn)
                .unwrap(),
            split_group_configs::table
                .filter(split_group_configs::split_provider_id.eq(self.fx.provider_id))
                .count()
                .get_result(conn)
                .unwrap(),
        ]
    }

    fn link_of(&self, person_id: Uuid) -> Option<String> {
        person_split_configs::table
            .filter(person_split_configs::person_id.eq(person_id))
            .select(person_split_configs::external_user_id)
            .first(&mut self.fx.pool.get().unwrap())
            .optional()
            .unwrap()
    }
}

fn link(external_user_id: &str, person_id: Uuid) -> Value {
    json!({"external_user_id": external_user_id, "action": "link", "person_id": person_id})
}

fn leave_out(external_user_id: &str) -> Value {
    json!({"external_user_id": external_user_id, "action": "leave_out"})
}

fn member_named<'a>(group: &'a Value, name: &str) -> &'a Value {
    group["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["person_name"] == name)
        .unwrap_or_else(|| panic!("no {} in {}", name, group))
}

#[tokio::test]
async fn test_import_creates_the_group_with_its_people_and_links() {
    let scene = Scene::new().await;

    let response = scene.import("  Goa  ", scene.members()).await;

    assert_status(&response, 201);
    let group: Value = extract_json(response);
    assert_eq!(group["name"], "Goa");
    assert_eq!(group["split_ways"], 4, "three members and the owner");
    assert_eq!(group["config"]["external_group_id"], EXTERNAL_GROUP_ID);
    for name in ["Group Member 1", "Group Member 2", "Someone Else"] {
        assert_eq!(member_named(&group, name)["has_provider_mapping"], true);
    }
    assert_eq!(
        scene.link_of(scene.fx.person_ids[1]),
        Some(scene.fx.member_external_ids[1].clone()),
        "a picked person is linked to the member"
    );
    let stranger = member_named(&group, "Someone Else")["person_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(scene.link_of(stranger), Some(STRANGER.to_string()));
    // The fixture has two people, one link and one group.
    assert_eq!(scene.saved(), [3, 3, 2, 1]);
}

#[tokio::test]
async fn test_import_leaves_out_who_the_user_says() {
    let scene = Scene::new().await;
    let mut members = scene.members();
    members[2] = leave_out(STRANGER);

    let group: Value = extract_json(scene.import("Goa", members).await);

    assert_eq!(group["split_ways"], 3);
    assert_eq!(scene.saved(), [2, 2, 2, 1]);
}

/// Someone who joined while the dialog was open must not silently be missing.
#[tokio::test]
async fn test_import_refuses_a_member_nobody_decided_on() {
    let scene = Scene::new().await;
    let mut members = scene.members();
    members.pop();
    scene.refused("Goa", members, 422, "Someone Else").await;
}

#[tokio::test]
async fn test_import_never_moves_a_link() {
    let scene = Scene::new().await;
    let ids = scene.fx.member_external_ids.clone();
    let [linked, unlinked] = scene.fx.person_ids[..] else {
        panic!("two people")
    };

    // The linked person as somebody else.
    let mut members = scene.members();
    members[0] = leave_out(&ids[0]);
    members[2] = link(STRANGER, linked);
    let text = "Group Member 1 is already linked to someone else";
    scene.refused("Goa", members, 422, text).await;

    // Another person, or a new one, for the member who is linked already.
    let text = "Group Member1 is already linked to one of your people";
    let mut members = scene.members();
    members[0] = link(&ids[0], unlinked);
    members[1] = leave_out(&ids[1]);
    scene.refused("Goa", members, 422, text).await;
    let mut members = scene.members();
    members[0] = json!({"external_user_id": ids[0], "action": "create", "name": "Twin"});
    scene.refused("Goa", members, 422, text).await;

    assert_eq!(scene.link_of(linked), Some(ids[0].clone()));
    assert_eq!(scene.link_of(unlinked), None);
}

#[tokio::test]
async fn test_import_refuses_choices_that_do_not_fit() {
    let scene = Scene::new().await;
    let unlinked = scene.fx.person_ids[1];
    let with = |extra: Value| [scene.members(), vec![extra]].concat();

    let gone = with(leave_out("12345"));
    scene.refused("Goa", gone, 422, "not in that group").await;
    let twice = with(leave_out(STRANGER));
    scene.refused("Goa", twice, 422, "listed twice").await;
    let mut same_person = scene.members();
    same_person[2] = link(STRANGER, unlinked);
    scene
        .refused("Goa", same_person, 422, "already linked to someone else")
        .await;
    let mut nameless = scene.members();
    nameless[2]["name"] = json!("  ");
    scene
        .refused("Goa", nameless, 422, "between 1 and 100")
        .await;
    scene
        .refused(" ", scene.members(), 422, "between 1 and 100")
        .await;

    let taken = "Taken";
    let body = json!({"name": taken});
    let response =
        post_authenticated(&scene.server, "/api/v1/split-groups", &scene.token, &body).await;
    assert_status(&response, 201);
    scene
        .refused(taken, scene.members(), 409, "already have a group called")
        .await;
}

#[tokio::test]
async fn test_a_provider_group_is_imported_once() {
    let scene = Scene::new().await;
    assert_status(&scene.import("Goa", scene.members()).await, 201);
    scene
        .refused("Goa again", scene.members(), 409, "“Goa” is already linked")
        .await;
}

#[tokio::test]
async fn test_import_refuses_what_belongs_to_another_user() {
    let scene = Scene::new().await;
    let other = Scene::new().await;

    let mut members = scene.members();
    members[2] = link(STRANGER, other.fx.person_ids[1]);
    scene.refused("Goa", members, 403, "does not belong").await;

    let body = json!({
        "split_provider_id": other.fx.provider_id,
        "external_group_id": EXTERNAL_GROUP_ID,
        "name": "Goa",
        "members": [],
    });
    let path = "/api/v1/split-groups/import";
    let response = post_authenticated(&scene.server, path, &scene.token, &body).await;
    assert_status(&response, 403);
}

#[tokio::test]
async fn test_import_from_a_provider_without_groups_says_so() {
    let scene = Scene::with(GroupFixtureOptions {
        provider_type: SplitProviderType::SplitPro,
        map_group: false,
        shape: ProviderGroupShape::NotSupported,
        ..Default::default()
    })
    .await;
    scene
        .refused("Goa", Vec::new(), 400, "cannot list its groups")
        .await;
}

/// What the import dialog and the comparison on the list are built from.
#[tokio::test]
async fn test_provider_groups_name_the_user_and_what_is_linked() {
    let scene = Scene::with(GroupFixtureOptions {
        member_count: 1,
        shape: ProviderGroupShape::WithStranger,
        ..Default::default()
    })
    .await;
    let path = format!(
        "/api/v1/integrations/providers/{}/groups",
        scene.fx.provider_id
    );

    let groups: Value = extract_json(get_authenticated(&scene.server, &path, &scene.token).await);

    assert_eq!(groups[0]["split_groups"][0]["id"], json!(scene.fx.group_id));
    let members: Vec<(&str, bool, usize)> = groups[0]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["full_name"].as_str().unwrap(),
                m["is_you"].as_bool().unwrap(),
                m["people"].as_array().unwrap().len(),
            )
        })
        .collect();
    assert_eq!(
        members,
        [
            ("Group Payer", true, 0),
            ("Group Member1", false, 1),
            ("Someone Else", false, 0),
        ]
    );
    assert_eq!(
        groups[0]["members"][1]["people"][0]["name"],
        "Group Member 1"
    );
}
