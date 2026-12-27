use std::{collections::HashMap, sync::Arc};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    routing::get,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::db::Db,
        remote::{couchdb::MemoryDocumentStore, fsm::MemoryMediaStore, redis_cache::MemoryCache},
    },
    presentation::api::{AppState, router},
};

const ADMIN_UUID: &str = "11111111-1111-4111-8111-111111111111";
const USER_UUID: &str = "22222222-2222-4222-8222-222222222222";

async fn build_app(github_url: &str) -> (Router, Arc<MemoryMediaStore>) {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(MemoryCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::from([
        ("DATABASE_URL".into(), "sqlite::memory:".into()),
        ("TASKS_GITHUB_RELEASE_API_URL".into(), github_url.to_owned()),
    ]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        db,
        docs,
        cache,
        media.clone(),
    ));
    (router(state), media)
}

fn multipart_upload_body(
    boundary: &str,
    version: &str,
    filename: &str,
    bytes: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n{version}\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn sample_dmg_bytes() -> Vec<u8> {
    let mut b = vec![0x78, 0x9c, 0x01, 0x02, 0x03, 0x04];
    b.resize(520, 0x55);
    let start = b.len() - 512;
    b[start..start + 4].copy_from_slice(b"koly");
    b
}

#[tokio::test]
async fn fsm_upload_public_metadata_binary_stream_range_head_and_admin_lifecycle() {
    let (app, media) = build_app("").await;
    let boundary = "----TasksBoundaryTest";
    let linux_bytes = vec![0x1f, 0x8b, 0x08, 0x00, 1, 2, 3, 4, 5, 6];
    let dmg_bytes = sample_dmg_bytes();
    let ipa_bytes = vec![b'P', b'K', 0x03, 0x04, 10, 20, 30, 40];

    // Standard user (access_level 3) and anonymous callers are rejected on admin upload.
    for headers in [
        vec![],
        vec![("x-uuid", USER_UUID), ("x-access-level", "3")],
    ] {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/admin/downloads/linux-x64")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            );
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let body = multipart_upload_body(boundary, "1.1.0", "tasks-linux-x64.tar.gz", &linux_bytes);
        let resp = app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        assert!(
            matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
            "unexpected status {}",
            resp.status()
        );
    }

    // Admin uploads Linux tar.gz, macOS .dmg, and iOS .ipa into isolated FSM namespace.
    let upload_cases = [
        ("linux-x64", "1.1.0", "tasks-linux-x64.tar.gz", linux_bytes.as_slice()),
        (
            "macos",
            "1.1.0",
            "tasks-1.1.0-macos-universal-development.dmg",
            dmg_bytes.as_slice(),
        ),
        (
            "ios",
            "1.1.0",
            "tasks-1.1.0-ios-universal-manual.ipa",
            ipa_bytes.as_slice(),
        ),
    ];

    let mut linux_release_id = String::new();
    for (platform, version, fname, payload) in upload_cases {
        let body = multipart_upload_body(boundary, version, fname, payload);
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/admin/downloads/{platform}"))
            .header("x-uuid", ADMIN_UUID)
            .header("x-access-level", "1")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let raw = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["data"]["release"]["is_active"], true);
        assert_eq!(v["data"]["release"]["sha256"], sha256_hex(payload));
        if platform == "linux-x64" {
            linux_release_id = v["data"]["release"]["release_id"].as_str().unwrap().to_owned();
        }
    }
    assert_eq!(media.len(), 3);

    // Public metadata endpoints work without auth and return FSM primary metadata.
    for (meta_path, expected_dl, expected_bytes) in [
        ("/downloads/linux-x64", "/downloads/linux-x64/tar.gz", linux_bytes.as_slice()),
        ("/downloads/macos/installer", "/downloads/macos/installer.dmg", dmg_bytes.as_slice()),
        ("/downloads/ios", "/downloads/ios/manual.ipa", ipa_bytes.as_slice()),
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(meta_path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let raw = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["data"]["available"], true);
        assert_eq!(v["data"]["source"], "fsm");
        assert_eq!(v["data"]["download_path"], expected_dl);
        assert_eq!(v["data"]["sha256"], sha256_hex(expected_bytes));
        assert_eq!(v["data"]["size_bytes"], expected_bytes.len() as u64);

        // GET binary download verifies headers and bytes.
        let dl_resp = app
            .clone()
            .oneshot(Request::builder().uri(expected_dl).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(dl_resp.status(), StatusCode::OK);
        assert!(dl_resp.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains("attachment;"));
        assert_eq!(
            dl_resp.headers()[header::ETAG].to_str().unwrap(),
            format!("\"{}\"", sha256_hex(expected_bytes))
        );
        let got_bytes = to_bytes(dl_resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(got_bytes.as_ref(), expected_bytes);

        // HEAD binary download verifies empty body with Content-Length.
        let head_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::HEAD)
                    .uri(expected_dl)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(
            head_resp.headers()[header::CONTENT_LENGTH].to_str().unwrap(),
            expected_bytes.len().to_string()
        );
        assert!(to_bytes(head_resp.into_body(), usize::MAX).await.unwrap().is_empty());
    }

    // Range request returns 206 Partial Content cleanly.
    let range_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/downloads/linux-x64/tar.gz")
                .header(header::RANGE, "bytes=0-3")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        to_bytes(range_resp.into_body(), usize::MAX).await.unwrap().as_ref(),
        &linux_bytes[0..4]
    );

    // Upload second Linux version -> re-activate first -> delete first.
    let linux_v2 = vec![0x1f, 0x8b, 0x08, 0x00, 9, 8, 7, 6];
    let body2 = multipart_upload_body(boundary, "1.1.1", "tasks-linux-x64.tar.gz", &linux_v2);
    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/admin/downloads/linux-x64")
                .header("x-uuid", ADMIN_UUID)
                .header("x-access-level", "1")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body2))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::CREATED);

    let act_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/admin/downloads/linux-x64/{linux_release_id}/activate"))
                .header("x-uuid", ADMIN_UUID)
                .header("x-access-level", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(act_resp.status(), StatusCode::OK);

    let del_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/admin/downloads/linux-x64/{linux_release_id}"))
                .header("x-uuid", ADMIN_UUID)
                .header("x-access-level", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn github_releases_fallback_resolves_metadata_and_streams_proxied_bytes() {
    let apk_bytes = vec![b'P', b'K', 0x03, 0x04, 1, 1, 2, 3, 5, 8];
    let apk_hash = sha256_hex(&apk_bytes);
    let dmg_bytes = sample_dmg_bytes();
    let dmg_hash = sha256_hex(&dmg_bytes);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let mock = Router::new()
        .route(
            "/releases",
            get({
                let base = base.clone();
                let apk_hash = apk_hash.clone();
                let dmg_hash = dmg_hash.clone();
                let apk_len = apk_bytes.len();
                let dmg_len = dmg_bytes.len();
                move || async move {
                    Json(json!([{
                        "tag_name": "v1.1.0",
                        "draft": false,
                        "prerelease": false,
                        "assets": [
                            {
                                "name": "tasks-1.1.0-android.apk",
                                "size": apk_len,
                                "digest": format!("sha256:{apk_hash}"),
                                "browser_download_url": format!("{base}/files/tasks-1.1.0-android.apk")
                            },
                            {
                                "name": "tasks-1.1.0-macos-universal.dmg",
                                "size": dmg_len,
                                "digest": format!("sha256:{dmg_hash}"),
                                "browser_download_url": format!("{base}/files/tasks-1.1.0-macos-universal.dmg")
                            }
                        ]
                    }]))
                }
            }),
        )
        .route(
            "/files/tasks-1.1.0-android.apk",
            get({
                let apk_bytes = apk_bytes.clone();
                move || async move { (StatusCode::OK, apk_bytes) }
            }),
        )
        .route(
            "/files/tasks-1.1.0-macos-universal.dmg",
            get({
                let dmg_bytes = dmg_bytes.clone();
                move || async move { (StatusCode::OK, dmg_bytes) }
            }),
        );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock).await;
    });

    let (app, _media) = build_app(&format!("{base}/releases")).await;

    // Android falls back to mock GitHub release when FSM has no Android release.
    let meta_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/downloads/android")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let raw = to_bytes(meta_resp.into_body(), usize::MAX).await.unwrap();
    let v: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(v["data"]["available"], true);
    assert_eq!(v["data"]["source"], "github");
    assert_eq!(v["data"]["sha256"], apk_hash);
    assert_eq!(v["data"]["download_path"], "/downloads/android/apk");

    let bin_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/downloads/android/apk")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bin_resp.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(bin_resp.into_body(), usize::MAX).await.unwrap().as_ref(),
        apk_bytes.as_slice()
    );

    // macOS installer .dmg streams through tasks_api proxy.
    let dmg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/downloads/macos/installer.dmg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dmg_resp.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(dmg_resp.into_body(), usize::MAX).await.unwrap().as_ref(),
        dmg_bytes.as_slice()
    );

    server.abort();
}
