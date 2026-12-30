//! Status codes for the frontend fallback (#122).
//!
//! Client-side routes must return 200 with `index.html`, while unknown API paths and
//! missing static assets must stay real 404s instead of being masked by the HTML shell.

use std::path::PathBuf;

use crate::common::create_test_server_with_static_dir;

const INDEX_HTML: &str = "<!doctype html><title>moc-spa-test</title>";
const ASSET_JS: &str = "console.log('moc');";

/// A throwaway static dir holding an `index.html` and one real asset.
struct StaticDir(PathBuf);

impl StaticDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("moc-spa-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("assets")).expect("create static dir");
        std::fs::write(dir.join("index.html"), INDEX_HTML).expect("write index.html");
        std::fs::write(dir.join("assets/app.js"), ASSET_JS).expect("write asset");
        Self(dir)
    }
}

impl Drop for StaticDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn test_spa_deep_links_return_200_with_index_html() {
    let static_dir = StaticDir::new();
    let server = create_test_server_with_static_dir(&static_dir.0).await;

    for path in [
        "/",
        "/transactions",
        "/accounts",
        "/accounts/3f1c2a4e-0000-4000-8000-000000000000",
        "/jobs/import/42",
        "/settings",
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status_code().as_u16(), 200, "GET {path}");
        assert_eq!(response.text(), INDEX_HTML, "GET {path} body");
    }
}

#[tokio::test]
async fn test_existing_static_asset_is_served() {
    let static_dir = StaticDir::new();
    let server = create_test_server_with_static_dir(&static_dir.0).await;

    let response = server.get("/assets/app.js").await;
    assert_eq!(response.status_code().as_u16(), 200);
    assert_eq!(response.text(), ASSET_JS);
}

#[tokio::test]
async fn test_missing_static_asset_returns_404_not_index() {
    let static_dir = StaticDir::new();
    let server = create_test_server_with_static_dir(&static_dir.0).await;

    for path in ["/assets/nope.js", "/assets/nope", "/favicon-missing.ico"] {
        let response = server.get(path).await;
        assert_eq!(response.status_code().as_u16(), 404, "GET {path}");
        assert!(
            !response.text().contains("moc-spa-test"),
            "GET {path} must not return index.html"
        );
    }
}

#[tokio::test]
async fn test_unknown_api_path_returns_json_404() {
    let static_dir = StaticDir::new();
    let server = create_test_server_with_static_dir(&static_dir.0).await;

    for path in [
        "/api",
        "/api/nope",
        "/api/v1/nonexistent",
        "/api/v2/transactions",
    ] {
        let response = server.get(path).await;
        assert_eq!(response.status_code().as_u16(), 404, "GET {path}");
        let body = response.text();
        assert!(
            !body.contains("moc-spa-test"),
            "GET {path} returned index.html"
        );
        let _: serde_json::Value =
            serde_json::from_str(&body).unwrap_or_else(|_| panic!("GET {path} body is not JSON"));
    }
}

/// A write to an API path that does not exist is a 404 like a read of it (#347). A page of
/// the web app does exist, so writing to one is still 405.
#[tokio::test]
async fn test_unknown_api_path_returns_404_for_writes_too() {
    let static_dir = StaticDir::new();
    let server = create_test_server_with_static_dir(&static_dir.0).await;

    for response in [
        server.post("/api/v1/nope").await,
        server.put("/api/v1/nope").await,
        server.delete("/api/v1/nope").await,
    ] {
        assert_eq!(response.status_code().as_u16(), 404);
        assert!(response.text().contains("API route not found"));
    }
    let response = server.post("/transactions").await;
    assert_eq!(response.status_code().as_u16(), 405);
}
