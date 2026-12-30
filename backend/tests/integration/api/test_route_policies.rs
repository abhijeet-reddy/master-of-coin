//! Every route has one declared access policy, and the server enforces it (#181).
//!
//! The route list is never hand-kept here: declared policies come from
//! `api::routes::route_policies`, and the served routes are read out of the axum router
//! itself, so a route registered around the policy table fails these tests.

use std::collections::{BTreeMap, BTreeSet};

use super::v2_helpers::*;
use crate::common::*;
use axum::{Router, routing::get};
use axum_test::{TestResponse, TestServer};
use http::Method;
use master_of_coin_backend::{
    api::{route_table::RouteEntry, routes::route_policies},
    auth::policy::{Policy, Scope},
    models::{
        ApiKeyScopes, NewBackgroundJob, OperationType, OperationType::*, ResourceType,
        ResourceType::*, ScopePermission,
    },
    repositories::background_job::BackgroundJobRepository,
    types::{JobStatus, JobType},
};
use serde_json::{Value, json};
use uuid::Uuid;

const ALL_SCOPES: [Scope; 10] = [
    (Transactions, Read),
    (Transactions, Write),
    (Accounts, Read),
    (Accounts, Write),
    (Budgets, Read),
    (Budgets, Write),
    (Categories, Read),
    (Categories, Write),
    (People, Read),
    (People, Write),
];

// ----------------------------------------------------------------------------
// Reading the routes axum serves
// ----------------------------------------------------------------------------

/// Every (method, path) in `router`, read from its pretty `Debug` output.
///
/// axum has no API to list routes, but its `Debug` prints each route's id with the
/// methods that have a handler, then a map from id to path. Panics if that format is not
/// recognised (an axum upgrade), so this can never silently check nothing.
fn served_routes(router: &Router) -> BTreeSet<(String, String)> {
    let dump = format!("{router:#?}");
    // The fallback router (the frontend) is printed after the path router.
    let dump = dump
        .split("\n    fallback_router:")
        .next()
        .expect("split always yields one part");

    let mut methods: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut paths: BTreeMap<String, String> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut in_paths = false;
    let mut lines = dump.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("paths: {") {
            in_paths = true;
        } else if line == "RouteId(" {
            let id = lines.next().expect("route id").trim_end_matches(',');
            let rest = lines.next().expect("route value");
            let value = rest.strip_prefix("): ").expect("`): value` after an id");
            if in_paths {
                let path = value.trim_end_matches(',').trim_matches('"');
                paths.insert(id.to_string(), path.to_string());
            } else {
                assert_eq!(
                    value, "MethodRouter(",
                    "route {id} is a nested service, which carries no policy"
                );
                methods.insert(id.to_string(), Vec::new());
                current = Some(id.to_string());
            }
        } else if let (Some(id), Some((field, value))) = (&current, line.split_once(": ")) {
            let is_method = [
                "get", "head", "delete", "options", "patch", "post", "put", "trace", "connect",
            ]
            .contains(&field);
            if is_method && value != "None," {
                let list = methods.get_mut(id).expect("current route is registered");
                list.push(field.to_uppercase());
            }
        }
    }

    assert!(!paths.is_empty(), "unrecognised Router debug format");
    assert_eq!(
        methods.keys().collect::<Vec<_>>(),
        paths.keys().collect::<Vec<_>>(),
        "every route id needs both methods and a path"
    );
    methods
        .into_iter()
        .flat_map(|(id, methods)| {
            assert!(!methods.is_empty(), "no methods read for {}", paths[&id]);
            let path = paths[&id].clone();
            methods.into_iter().map(move |m| (m, path.clone()))
        })
        .collect()
}

fn declared_routes() -> BTreeSet<(String, String)> {
    route_policies()
        .into_iter()
        .map(|entry| (entry.method.to_string(), entry.path))
        .collect()
}

#[tokio::test]
async fn test_every_served_route_has_a_declared_policy() {
    let served = served_routes(&create_test_router());
    let declared = declared_routes();

    let undeclared: Vec<_> = served.difference(&declared).collect();
    assert!(
        undeclared.is_empty(),
        "routes served without a declared policy: {undeclared:?}"
    );
    let missing: Vec<_> = declared.difference(&served).collect();
    assert!(
        missing.is_empty(),
        "policies for routes that are not served: {missing:?}"
    );
    assert_eq!(
        route_policies().len(),
        declared.len(),
        "a route is declared twice"
    );
}

/// The check above has teeth: a route added around the table is reported.
#[tokio::test]
async fn test_a_route_added_without_a_policy_is_detected() {
    let router = create_test_router()
        .route("/api/v1/sneaky", get(|| async { "open" }))
        .route("/api/v1/version", axum::routing::post(|| async { "open" }));

    let served = served_routes(&router);
    let undeclared: Vec<_> = served
        .difference(&declared_routes())
        .map(|(method, path)| format!("{method} {path}"))
        .collect();

    assert_eq!(undeclared, ["GET /api/v1/sneaky", "POST /api/v1/version"]);
}

// ----------------------------------------------------------------------------
// Which policy each kind of route gets
// ----------------------------------------------------------------------------

fn policy_of(method: &str, path: &str) -> Policy {
    let path = if path == "/health" {
        path.to_string()
    } else {
        format!("/api/v1{path}")
    };
    route_policies()
        .into_iter()
        .find(|entry| entry.method.as_str() == method && entry.path == path)
        .unwrap_or_else(|| panic!("{method} {path} is not registered"))
        .policy
}

/// The routes that let any key in are exactly the ones agreed in #181, and no scoped
/// route has an empty permission list (which would be the same as any key).
#[test]
fn test_only_the_agreed_routes_are_public_or_open_to_any_key() {
    let with = |policy: Policy| -> BTreeSet<String> {
        route_policies()
            .into_iter()
            .filter(|entry| entry.policy == policy)
            .map(|entry| format!("{} {}", entry.method, entry.path))
            .collect()
    };
    let set = |routes: &[&str]| -> BTreeSet<String> {
        routes.iter().map(|route| route.to_string()).collect()
    };

    assert_eq!(
        with(Policy::Public),
        set(&[
            "GET /health",
            "POST /api/v1/auth/register",
            "POST /api/v1/auth/login",
            "GET /api/v1/integrations/splitwise/callback",
            "GET /api/v1/bank-providers/truelayer/callback",
        ])
    );
    assert_eq!(
        with(Policy::AnyKey),
        set(&[
            "GET /api/v1/auth/me",
            "GET /api/v1/preferences",
            "GET /api/v1/version",
            "GET /api/v1/exchange-rates",
            "GET /api/v1/exchange-rates/into",
        ])
    );
    assert!(with(Policy::Scopes(&[])).is_empty());
}

/// The routes that had no permission before #181, with the ones agreed there.
#[test]
fn test_formerly_open_routes_have_the_agreed_permissions() {
    // An empty list means session only.
    let session: &[Scope] = &[];
    let agreed: &[(&str, &[Scope])] = &[
        ("GET /api-keys", session),
        ("POST /api-keys", session),
        ("GET /api-keys/:id", session),
        ("PATCH /api-keys/:id", session),
        ("DELETE /api-keys/:id", session),
        ("PATCH /auth/me", session),
        ("POST /auth/change-password", session),
        ("PUT /preferences", session),
        ("GET /integrations/providers", &[(People, Read)]),
        ("GET /integrations/providers/:id/friends", &[(People, Read)]),
        ("GET /integrations/providers/:id/groups", &[(People, Read)]),
        ("GET /integrations/splitwise/friends", &[(People, Read)]),
        ("GET /integrations/splitpro/friends", &[(People, Read)]),
        ("GET /integrations/splitwise/auth-url", &[(People, Write)]),
        ("POST /integrations/splitpro/connect", &[(People, Write)]),
        ("DELETE /integrations/providers/:id", &[(People, Write)]),
        (
            "POST /integrations/splitwise/sync-external-expense",
            &[(Transactions, Write)],
        ),
        ("GET /bank-providers", &[(Accounts, Read)]),
        ("GET /bank-providers/:id/balance", &[(Accounts, Read)]),
        ("GET /bank-providers/:id/accounts", &[(Accounts, Read)]),
        (
            "GET /bank-providers/truelayer/auth-url",
            &[(Accounts, Write)],
        ),
        ("DELETE /bank-providers/:id", &[(Accounts, Write)]),
        ("POST /bank-providers/:id/sync", &[(Accounts, Write)]),
        ("PUT /bank-providers/:id/link-account", &[(Accounts, Write)]),
        ("GET /bank-providers/sync/:job_id", &[(Transactions, Read)]),
        (
            "POST /bank-providers/sync/:job_id/import",
            &[(Transactions, Write)],
        ),
        ("GET /accounts/summary", &[(Accounts, Read)]),
        ("GET /analytics/net-worth", &[(Transactions, Read)]),
        ("GET /analytics/category-breakdown", &[(Transactions, Read)]),
        (
            "GET /dashboard",
            &[
                (Accounts, Read),
                (Transactions, Read),
                (Budgets, Read),
                (People, Read),
            ],
        ),
    ];
    for (route, expected) in agreed {
        let (method, path) = route.split_once(' ').unwrap();
        match policy_of(method, path) {
            Policy::SessionOnly => assert!(expected.is_empty(), "{route} is session only"),
            Policy::Scopes(actual) => assert_eq!(actual, *expected, "{route}"),
            other => panic!("{route} is {other:?}"),
        }
    }
}

// ----------------------------------------------------------------------------
// The server enforces the declared policies
// ----------------------------------------------------------------------------

fn key_scopes(held: &[Scope]) -> ApiKeyScopes {
    let of = |resource: ResourceType| -> Vec<ScopePermission> {
        held.iter()
            .filter(|(r, _)| *r == resource)
            .map(|(_, operation)| match operation {
                OperationType::Read => ScopePermission::Read,
                OperationType::Write => ScopePermission::Write,
            })
            .collect()
    };
    ApiKeyScopes {
        transactions: of(Transactions),
        accounts: of(Accounts),
        budgets: of(Budgets),
        categories: of(Categories),
        people: of(People),
    }
}

/// API keys by the permissions they hold, each created once.
struct Keys<'a> {
    server: &'a TestServer,
    session: &'a str,
    issued: BTreeMap<String, String>,
}

impl<'a> Keys<'a> {
    fn new(server: &'a TestServer, session: &'a str) -> Self {
        Self {
            server,
            session,
            issued: BTreeMap::new(),
        }
    }

    async fn holding(&mut self, held: &[Scope]) -> String {
        let name = format!("{held:?}");
        if let Some(key) = self.issued.get(&name) {
            return key.clone();
        }
        let key = api_key(self.server, self.session, key_scopes(held)).await;
        self.issued.insert(name, key.clone());
        key
    }
}

/// Call a route with ids that match nothing and an empty body.
async fn call(server: &TestServer, entry: &RouteEntry, token: &str) -> TestResponse {
    let path = entry
        .path
        .split('/')
        .map(|segment| match segment.strip_prefix(':') {
            Some(_) => Uuid::new_v4().to_string(),
            None => segment.to_string(),
        })
        .collect::<Vec<_>>()
        .join("/");
    let request = server
        .method(entry.method.clone(), &path)
        .add_header("Authorization", format!("Bearer {token}"));
    if entry.method == Method::GET {
        request.await
    } else {
        request.json(&json!({})).await
    }
}

/// Whether the policy let the caller through. The handler may still answer 4xx for the
/// made-up ids and empty body.
fn reached_handler(response: &TestResponse) -> bool {
    let status = response.status_code().as_u16();
    assert_ne!(status, 401, "the token itself must be valid");
    assert_ne!(status, 405, "the route must exist");
    let text = response.text();
    !(status == 403
        && (text.contains("Insufficient permissions") || text.contains("signed-in user session")))
}

#[tokio::test]
async fn test_every_policy_is_enforced() {
    let server = create_test_server().await;
    let user = new_user(&server, "policies").await;
    let mut keys = Keys::new(&server, user.token());

    for entry in route_policies() {
        let route = format!("{} {}", entry.method, entry.path);
        match entry.policy {
            Policy::Public => {
                // No token: whatever the handler says, it is not an auth refusal.
                let response = server.method(entry.method.clone(), &entry.path).await;
                assert!(
                    ![401, 403].contains(&response.status_code().as_u16()),
                    "{route} should need no sign-in"
                );
                continue;
            }
            Policy::AnyKey => {
                for scope in [(Categories, Read), (People, Write)] {
                    let key = keys.holding(&[scope]).await;
                    let response = call(&server, &entry, &key).await;
                    assert!(reached_handler(&response), "{route} is open to any key");
                }
            }
            Policy::SessionOnly => {
                let key = keys.holding(&ALL_SCOPES).await;
                let response = call(&server, &entry, &key).await;
                assert_eq!(response.status_code(), 403, "{route} with every permission");
                assert!(response.text().contains("signed-in user session"));
            }
            Policy::Scopes(needed) => {
                let key = keys.holding(needed).await;
                let response = call(&server, &entry, &key).await;
                assert!(
                    reached_handler(&response),
                    "{route} should accept a key with exactly {needed:?}: {}",
                    response.text()
                );
                for missing in needed {
                    let held: Vec<Scope> = ALL_SCOPES
                        .into_iter()
                        .filter(|scope| scope != missing)
                        .collect();
                    let key = keys.holding(&held).await;
                    let response = call(&server, &entry, &key).await;
                    assert_eq!(response.status_code(), 403, "{route} without {missing:?}");
                    let named = format!("{:?} access to {:?}", missing.1, missing.0);
                    let text = response.text();
                    assert!(text.contains(&named), "{route} names {named}: {text}");
                }
            }
        }

        // No token at all is refused, and a session is always let in.
        let response = server.method(entry.method.clone(), &entry.path).await;
        assert_eq!(response.status_code(), 401, "{route} without a token");
        let response = call(&server, &entry, user.token()).await;
        assert!(reached_handler(&response), "{route} with a session");
    }
}

#[tokio::test]
async fn test_a_read_only_key_cannot_change_data() {
    let server = create_test_server().await;
    let user = new_user(&server, "readonly").await;
    let reads: Vec<Scope> = ALL_SCOPES.into_iter().filter(|s| s.1 == Read).collect();
    let key = api_key(&server, user.token(), key_scopes(&reads)).await;

    // Drift detection only compares, so read is enough (#181).
    let compares_only = [
        "POST /api/v1/drift-detection",
        "POST /api/v1/drift-detection/:job_id/retry",
    ];
    // GETs that start a provider connection.
    let changing_gets = [
        "GET /api/v1/integrations/splitwise/auth-url",
        "GET /api/v1/bank-providers/truelayer/auth-url",
    ];

    let mut refused = 0;
    for entry in route_policies() {
        let route = format!("{} {}", entry.method, entry.path);
        let changes_data = entry.method != Method::GET || changing_gets.contains(&route.as_str());
        if entry.policy == Policy::Public
            || !changes_data
            || compares_only.contains(&route.as_str())
        {
            continue;
        }
        let response = call(&server, &entry, &key).await;
        assert!(
            !reached_handler(&response),
            "{route} let a read-only key in"
        );
        refused += 1;
    }
    assert!(refused > 50, "only {refused} routes checked");
}

#[tokio::test]
async fn test_a_key_with_every_permission_cannot_manage_api_keys() {
    let server = create_test_server().await;
    let user = new_user(&server, "keymgmt").await;
    let key = api_key(&server, user.token(), key_scopes(&ALL_SCOPES)).await;

    // The user's real key, not a made-up id: a 404 would prove nothing.
    let listed: Value =
        extract_json(get_authenticated(&server, "/api/v1/api-keys", user.token()).await);
    let id = str_of(&listed["api_keys"][0], "id").to_string();
    let path = format!("/api/v1/api-keys/{id}");
    let bearer = format!("Bearer {key}");

    let create = json!({"name": "minted", "scopes": {"people": ["read"]}, "expires_in_days": 1});
    for (method, path, body) in [
        (Method::GET, "/api/v1/api-keys", json!({})),
        (Method::POST, "/api/v1/api-keys", create),
        (Method::GET, path.as_str(), json!({})),
        (Method::PATCH, path.as_str(), json!({"name": "renamed"})),
        (Method::DELETE, path.as_str(), json!({})),
    ] {
        let response = server
            .method(method.clone(), path)
            .add_header("Authorization", bearer.clone())
            .json(&body)
            .await;
        assert_eq!(response.status_code(), 403, "{method} {path}");
    }

    // Nothing changed.
    let after: Value =
        extract_json(get_authenticated(&server, "/api/v1/api-keys", user.token()).await);
    assert_eq!(after["api_keys"].as_array().unwrap().len(), 1);
    assert_eq!(after["api_keys"][0]["name"], listed["api_keys"][0]["name"]);
    assert_eq!(after["api_keys"][0]["status"], json!("active"));
}

#[tokio::test]
async fn test_a_transactions_write_key_can_still_create_a_transaction() {
    let server = create_test_server().await;
    let user = new_user(&server, "txwrite").await;
    let account = create_test_account(&server, user.token(), "Everyday").await;
    let key = api_key(&server, user.token(), key_scopes(&[(Transactions, Write)])).await;

    let response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &key,
        &json!({
            "account_id": account.id,
            "title": "Coffee",
            "amount": -3.5,
            "date": "2026-12-01T09:00:00Z",
        }),
    )
    .await;
    assert_status(&response, 201);

    // Write does not include read.
    let response = get_authenticated(&server, "/api/v1/transactions", &key).await;
    assert_status(&response, 403);
}

/// Settling writes a transaction to an account, so People write alone is not enough.
#[tokio::test]
async fn test_settling_a_debt_needs_transactions_write() {
    let server = create_test_server().await;
    let user = new_user(&server, "settle").await;
    let account = create_test_account(&server, user.token(), "Everyday").await;
    let person = create_test_person(&server, user.token(), "Robin").await;
    let path = format!("/api/v1/people/{}/settle", person.id);
    let body = json!({"amount": 10.0, "account_id": account.id});

    let people_only = api_key(&server, user.token(), key_scopes(&[(People, Write)])).await;
    let response = post_authenticated(&server, &path, &people_only, &body).await;
    assert_status(&response, 403);
    assert!(response.text().contains("Write access to Transactions"));

    let both = key_scopes(&[(People, Write), (Transactions, Write)]);
    let both = api_key(&server, user.token(), both).await;
    let response = post_authenticated(&server, &path, &both, &body).await;
    assert_success(&response);
}

// ----------------------------------------------------------------------------
// Jobs and schedules: the job type decides the rest
// ----------------------------------------------------------------------------

fn job(user_id: Uuid, job_type: JobType) -> Uuid {
    BackgroundJobRepository::create_job(
        &get_test_db_pool(),
        NewBackgroundJob {
            user_id,
            job_type,
            // Not PENDING, so nothing ever picks it up.
            status: JobStatus::Failed,
            previous_job_id: None,
            input: None,
        },
    )
    .expect("create job")
    .id
}

fn job_types(response: TestResponse) -> Vec<String> {
    let rows: Vec<Value> = extract_json(response);
    rows.iter()
        .map(|row| str_of(row, "job_type").to_string())
        .collect()
}

#[tokio::test]
async fn test_portfolio_jobs_need_accounts_read() {
    let server = create_test_server().await;
    let user = new_user(&server, "jobtypes").await;
    let drift = job(user.id(), JobType::DriftDetection);
    // Newest rows, so filtering after the page was cut would return a short page.
    let portfolio = job(user.id(), JobType::PortfolioSync);
    job(user.id(), JobType::PortfolioSync);

    let without = api_key(&server, user.token(), key_scopes(&[(Transactions, Read)])).await;
    let with = key_scopes(&[(Transactions, Read), (Accounts, Read)]);
    let with = api_key(&server, user.token(), with).await;

    // List
    let list = |path: &'static str, token: String| {
        let server = &server;
        async move {
            let response = get_authenticated(server, path, &token).await;
            assert_status(&response, 200);
            job_types(response)
        }
    };
    let everything = ["PORTFOLIO_SYNC", "PORTFOLIO_SYNC", "DRIFT_DETECTION"];
    assert_eq!(
        list("/api/v1/jobs", without.clone()).await,
        ["DRIFT_DETECTION"]
    );
    assert_eq!(
        list("/api/v1/jobs?limit=1", without.clone()).await,
        ["DRIFT_DETECTION"]
    );
    let only = "/api/v1/jobs?job_type=PORTFOLIO_SYNC";
    assert!(list(only, without.clone()).await.is_empty());
    assert_eq!(list("/api/v1/jobs", with.clone()).await, everything);
    assert_eq!(
        list("/api/v1/jobs", user.token().to_string()).await,
        everything
    );
    assert_eq!(list(only, with.clone()).await.len(), 2);

    // One job
    for (id, token, expected) in [
        (portfolio, without.as_str(), 403),
        (drift, without.as_str(), 200),
        (portfolio, with.as_str(), 200),
        (portfolio, user.token(), 200),
    ] {
        let response = get_authenticated(&server, &format!("/api/v1/jobs/{id}"), token).await;
        assert_status(&response, expected);
        if expected == 403 {
            assert!(response.text().contains("Read access to Accounts"));
        }
    }
}

async fn schedule(server: &TestServer, token: &str, job_type: &str) -> TestResponse {
    let body = json!({
        "name": format!("Nightly {job_type}"),
        "job_type": job_type,
        "cron_expr": "0 3 * * *",
    });
    post_authenticated(server, "/api/v1/schedules", token, &body).await
}

/// A schedule must not be a way to start a job the key could not start directly.
#[tokio::test]
async fn test_schedules_need_the_permission_of_the_job_they_run() {
    let server = create_test_server().await;
    let user = new_user(&server, "schedtypes").await;
    let tx = [(Transactions, Read), (Transactions, Write)];
    let tx_only = api_key(&server, user.token(), key_scopes(&tx)).await;
    let full = api_key(&server, user.token(), key_scopes(&ALL_SCOPES)).await;

    for job_type in ["DRIFT_DETECTION", "BULK_SYNC"] {
        assert_status(&schedule(&server, &tx_only, job_type).await, 201);
    }
    for job_type in ["PORTFOLIO_SYNC", "BANK_SYNC"] {
        let response = schedule(&server, &tx_only, job_type).await;
        assert_status(&response, 403);
        assert!(response.text().contains("Write access to Accounts"));

        let response = schedule(&server, &full, job_type).await;
        assert_status(&response, 201);
        let created: Value = extract_json(response);
        let path = format!("/api/v1/schedules/{}", str_of(&created, "id"));
        let run = format!("{path}/run");

        // Neither changed, run nor deleted without Accounts write.
        let body = json!({"is_active": false});
        assert_status(
            &put_authenticated(&server, &path, &tx_only, &body).await,
            403,
        );
        assert_status(
            &post_authenticated(&server, &run, &tx_only, &json!({})).await,
            403,
        );
        assert_status(&delete_authenticated(&server, &path, &tx_only).await, 403);
        assert_status(&put_authenticated(&server, &path, &full, &body).await, 200);

        // Portfolio schedules are hidden like portfolio jobs. Bank syncs hold
        // transactions, so Transactions read is enough to see them.
        let expected = if job_type == "PORTFOLIO_SYNC" {
            403
        } else {
            200
        };
        assert_status(&get_authenticated(&server, &path, &tx_only).await, expected);
        assert_status(&get_authenticated(&server, &path, &full).await, 200);
    }

    let seen = job_types(get_authenticated(&server, "/api/v1/schedules", &tx_only).await);
    assert_eq!(seen, ["BANK_SYNC", "BULK_SYNC", "DRIFT_DETECTION"]);
    let all = job_types(get_authenticated(&server, "/api/v1/schedules", user.token()).await);
    assert_eq!(all.len(), 4);
}
