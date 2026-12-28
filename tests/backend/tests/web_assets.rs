use api::{ApiConfig, ApiServer};
use axum::{Router, http::StatusCode};
use backend::WebAssets;
use tokio::net::TcpListener;

async fn spawn(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn serves_embedded_web_assets_with_gzip_mime_types_and_spa_fallback() {
    static TEST_ASSETS: &[(&str, &[u8])] = &[
        (
            "index.html",
            b"<!doctype html><title>embedded-localchat</title>",
        ),
        ("app.wasm", b"\0asm\x01\0\0\0"),
    ];

    let api_router = ApiServer::build(ApiConfig::new()).await;
    let router = WebAssets::attach_embedded(api_router, TEST_ASSETS);
    let backend_url = spawn(router).await;

    let client = reqwest::Client::new();
    let gzip_resp = client
        .get(format!("{backend_url}/"))
        .header("accept-encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(gzip_resp.status(), StatusCode::OK);
    assert!(
        gzip_resp
            .headers()
            .get("cross-origin-embedder-policy")
            .is_none()
    );
    assert_eq!(
        gzip_resp
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );

    let wasm_resp = client
        .get(format!("{backend_url}/app.wasm"))
        .send()
        .await
        .unwrap();
    assert_eq!(wasm_resp.status(), StatusCode::OK);
    assert_eq!(
        wasm_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/wasm")
    );

    for route in [
        "/chat",
        "/chat/conv-123",
        "/weights",
        "/weights/",
        "/settings",
    ] {
        let fallback = client
            .get(format!("{backend_url}{route}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            fallback.status(),
            StatusCode::OK,
            "route {route} should serve index.html"
        );
        assert!(
            fallback
                .headers()
                .get("cross-origin-embedder-policy")
                .is_none()
        );
        assert!(
            fallback
                .text()
                .await
                .unwrap()
                .contains("embedded-localchat")
        );
    }

    for missing in [
        "/api/nonexistent",
        "/api",
        "/v1",
        "/v1/",
        "/v1/models",
        "/v1/unknown",
        "/missing.js",
        "/chat/missing.wasm",
    ] {
        let resp = client
            .get(format!("{backend_url}{missing}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "missing path {missing} should return 404 instead of index.html"
        );
        let body = resp.text().await.unwrap();
        assert!(
            !body.contains("embedded-localchat"),
            "path {missing} must never serve index.html"
        );
    }
}
