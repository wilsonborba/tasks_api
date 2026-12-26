use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, Request, StatusCode, header},
    routing::post,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs, settings::Settings},
    dal::{
        local::db::Db,
        remote::{
            couchdb::MemoryDocumentStore,
            events::{MemoryEventPublisher, sign_payload_hmac_sha256, workspace_events_channel},
            fsm::MemoryMediaStore,
            redis_cache::{CacheFuture, CacheStore, MemoryCache},
        },
    },
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";

struct SpyCache {
    inner: MemoryCache,
    hits: AtomicUsize,
    sets: AtomicUsize,
    invalidations: AtomicUsize,
}

impl SpyCache {
    fn new() -> Self {
        Self {
            inner: MemoryCache::new(),
            hits: AtomicUsize::new(0),
            sets: AtomicUsize::new(0),
            invalidations: AtomicUsize::new(0),
        }
    }
}

impl CacheStore for SpyCache {
    fn get<'a>(&'a self, key: &'a str) -> CacheFuture<'a, Option<String>> {
        Box::pin(async move {
            let res = self.inner.get(key).await;
            if res.is_some() {
                self.hits.fetch_add(1, Ordering::SeqCst);
            }
            res
        })
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a str, ttl_secs: u64) -> CacheFuture<'a, ()> {
        Box::pin(async move {
            self.sets.fetch_add(1, Ordering::SeqCst);
            self.inner.set(key, value, ttl_secs).await;
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> CacheFuture<'a, ()> {
        self.inner.delete(key)
    }

    fn invalidate_prefix<'a>(&'a self, prefix: &'a str) -> CacheFuture<'a, usize> {
        Box::pin(async move {
            self.invalidations.fetch_add(1, Ordering::SeqCst);
            self.inner.invalidate_prefix(prefix).await
        })
    }

    fn check_ready(&self) -> CacheFuture<'_, bool> {
        self.inner.check_ready()
    }
}

struct Harness {
    app: Router,
    state: Arc<AppState>,
    docs: Arc<MemoryDocumentStore>,
    cache: Arc<SpyCache>,
    publisher: Arc<MemoryEventPublisher>,
    logs_rx: broadcast::Receiver<String>,
}

async fn setup() -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(SpyCache::new());
    let media = Arc::new(MemoryMediaStore::new());
    let publisher = Arc::new(MemoryEventPublisher::new());

    let settings = Settings::from_map(&HashMap::new());
    let logs_tx = logs::init(&settings);
    let logs_rx = logs_tx.subscribe();
    let state = Arc::new(
        AppState::with_stores(settings, logs_tx, db, docs.clone(), cache.clone(), media)
            .with_event_publisher(publisher.clone()),
    );

    Harness {
        app: router(state.clone()),
        state,
        docs,
        cache,
        publisher,
        logs_rx,
    }
}

async fn json_req(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    (status, json)
}

#[tokio::test]
async fn cycles_and_milestones_crud_assignment_and_rollup() {
    let h = setup().await;
    let owner = [("x-uuid", USER_A)];

    let (st, ws_resp) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &owner,
        Some(json!({ "name": "Roadmap Team" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_id = ws_resp["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, proj_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/projects"),
        &owner,
        Some(json!({ "name": "Engine Core", "key_prefix": "ENG" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let project_id = proj_resp["data"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create invalid date range cycle -> 422
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/cycles"),
        &owner,
        Some(json!({
            "name": "Bad Sprint",
            "start_date": "2027-02-10",
            "end_date": "2027-02-01"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Create Sprint 1 + Milestone M1
    let (st, cyc_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/cycles"),
        &owner,
        Some(json!({
            "name": "Sprint 1",
            "project_id": project_id,
            "start_date": "2027-01-04",
            "end_date": "2027-01-17",
            "state": "active"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cycle_id = cyc_resp["data"]["cycle"]["id"].as_str().unwrap().to_owned();
    assert_eq!(cyc_resp["data"]["cycle"]["rollup"]["total_tasks"], 0);

    let (st, ms_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/milestones"),
        &owner,
        Some(json!({
            "name": "v1.0 Alpha",
            "project_id": project_id,
            "target_date": "2027-01-31",
            "state": "open"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let milestone_id = ms_resp["data"]["milestone"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create 3 tasks (completed, in_progress, todo)
    let mut task_ids = Vec::new();
    for (title, status) in [("T1", "completed"), ("T2", "in_progress"), ("T3", "todo")] {
        let (st, t) = json_req(
            &h.app,
            "POST",
            &format!("/workspaces/{ws_id}/tasks"),
            &owner,
            Some(json!({
                "title": title,
                "project_id": project_id,
                "status": status
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        task_ids.push(t["data"]["task"]["id"].as_str().unwrap().to_owned());
    }

    // Assign all 3 to Cycle, 2 to Milestone
    let (st, cyc_assign) = json_req(
        &h.app,
        "POST",
        &format!("/cycles/{cycle_id}/tasks"),
        &owner,
        Some(json!({ "task_ids": task_ids })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cyc_assign["data"]["cycle"]["rollup"]["total_tasks"], 3);
    assert_eq!(cyc_assign["data"]["cycle"]["rollup"]["completed_tasks"], 1);
    assert_eq!(
        cyc_assign["data"]["cycle"]["rollup"]["in_progress_tasks"],
        1
    );
    let pct = cyc_assign["data"]["cycle"]["rollup"]["completion_percent"]
        .as_f64()
        .unwrap();
    assert!((pct - 33.33).abs() < 0.05);

    let (st, ms_assign) = json_req(
        &h.app,
        "POST",
        &format!("/milestones/{milestone_id}/tasks"),
        &owner,
        Some(json!({ "task_ids": [&task_ids[0], &task_ids[1]] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        ms_assign["data"]["milestone"]["rollup"]["completed_tasks"],
        1
    );
    assert_eq!(ms_assign["data"]["milestone"]["rollup"]["total_tasks"], 2);
    assert_eq!(
        ms_assign["data"]["milestone"]["rollup"]["completion_percent"],
        50.0
    );

    // List cycle tasks + remove one task -> rollup updates to 2 total, 1 completed = 50%
    let (st, list_ct) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/cycles/{cycle_id}/tasks"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_ct["data"]["tasks"].as_array().unwrap().len(), 3);

    let (st, removed) = json_req(
        &h.app,
        "DELETE",
        &format!("/cycles/{cycle_id}/tasks/{}", task_ids[2]),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(removed["data"]["cycle"]["rollup"]["total_tasks"], 2);
    assert_eq!(
        removed["data"]["cycle"]["rollup"]["completion_percent"],
        50.0
    );

    // Update cycle state to completed
    let (st, cyc_patch) = json_req(
        &h.app,
        "PATCH",
        &format!("/workspaces/{ws_id}/cycles/{cycle_id}"),
        &owner,
        Some(json!({ "state": "completed" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cyc_patch["data"]["cycle"]["state"], "completed");

    h.state.events.flush().await;
}

#[tokio::test]
async fn saved_views_validation_all_four_view_types_and_redis_cache() {
    let h = setup().await;
    let owner = [("x-uuid", USER_A)];

    let (_, ws_resp) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &owner,
        Some(json!({ "name": "Views Workspace" })),
    )
    .await;
    let ws_id = ws_resp["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create tasks with dates, priorities, and a workflow flag
    let (_, flag_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/workflow-flags"),
        &owner,
        Some(json!({ "name": "QA", "bound_status": "in_progress" })),
    )
    .await;
    let qa_flag_id = flag_resp["data"]["workflow_flag"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, cycle_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/cycles"),
        &owner,
        Some(json!({
            "name": "Sprint X",
            "start_date": "2027-03-01",
            "end_date": "2027-03-14"
        })),
    )
    .await;
    let cycle_id = cycle_resp["data"]["cycle"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, t1) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &owner,
        Some(json!({
            "title": "Alpha task",
            "status": "todo",
            "priority": 1,
            "start_date": "2027-03-02",
            "due_date": "2027-03-05"
        })),
    )
    .await;
    let t1_id = t1["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, t2) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &owner,
        Some(json!({
            "title": "Beta task",
            "workflow_flag_id": qa_flag_id,
            "priority": 2,
            "due_date": "2027-03-05"
        })),
    )
    .await;
    let t2_id = t2["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, t3) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &owner,
        Some(json!({
            "title": "Gamma undated",
            "status": "completed",
            "priority": 3
        })),
    )
    .await;
    let t3_id = t3["data"]["task"]["id"].as_str().unwrap().to_owned();

    json_req(
        &h.app,
        "POST",
        &format!("/cycles/{cycle_id}/tasks"),
        &owner,
        Some(json!({ "task_ids": [&t1_id, &t2_id] })),
    )
    .await;

    // Invalid spec field rejected with 422 before CouchDB write
    let doc_count_before = h.docs.len();
    let (st, bad_view) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/views"),
        &owner,
        Some(json!({
            "name": "Invalid View",
            "view_type": "list",
            "spec": { "unknown_field": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_view["message"]["code"], "validation_failed");
    assert_eq!(h.docs.len(), doc_count_before);

    // 1. LIST view filtered by cycle_id with page_size=1
    let (st, list_view) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/views"),
        &owner,
        Some(json!({
            "name": "Sprint List",
            "view_type": "list",
            "spec": {
                "filters": { "cycle_id": cycle_id },
                "sort_by": "priority",
                "sort_order": "asc",
                "page_size": 1
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let list_view_id = list_view["data"]["view"]["id"].as_str().unwrap().to_owned();

    // First execute misses cache and stores thin result in Redis
    let sets_before = h.cache.sets.load(Ordering::SeqCst);
    let hits_before = h.cache.hits.load(Ordering::SeqCst);
    let (st, exec_list) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{list_view_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exec_list["data"]["result"]["view_type"], "list");
    assert_eq!(exec_list["data"]["result"]["total_count"], 2);
    assert_eq!(
        exec_list["data"]["result"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        exec_list["data"]["result"]["items"][0]["title"],
        "Alpha task"
    );
    assert!(
        exec_list["data"]["result"]["items"][0]
            .get("description")
            .is_none()
    );
    assert!(exec_list["data"]["result"]["has_more"].as_bool().unwrap());
    assert_eq!(h.cache.sets.load(Ordering::SeqCst), sets_before + 1);

    // Second execute hits Redis cache
    let (st, exec_list_cached) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{list_view_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h.cache.hits.load(Ordering::SeqCst), hits_before + 1);
    assert_eq!(
        exec_list_cached["data"]["result"],
        exec_list["data"]["result"]
    );

    // Updating a task invalidates the workspace cache cleanly
    let inv_before = h.cache.invalidations.load(Ordering::SeqCst);
    let (st, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{t1_id}"),
        &owner,
        Some(json!({ "title": "Alpha renamed" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(h.cache.invalidations.load(Ordering::SeqCst) > inv_before);

    let (st, exec_list_after) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{list_view_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        exec_list_after["data"]["result"]["items"][0]["title"],
        "Alpha renamed"
    );

    // 2. BOARD view grouped by status
    let (st, board_view) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/views"),
        &owner,
        Some(json!({
            "name": "Status Board",
            "view_type": "board",
            "spec": { "group_by": "status", "include_completed": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let board_id = board_view["data"]["view"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, exec_board) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{board_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exec_board["data"]["result"]["view_type"], "board");
    let cols = exec_board["data"]["result"]["columns"].as_array().unwrap();
    assert_eq!(cols.len(), 5);
    assert_eq!(cols[1]["key"], "todo");
    assert_eq!(cols[1]["count"], 1);
    assert_eq!(cols[2]["key"], "in_progress");
    assert_eq!(cols[2]["count"], 1);
    assert_eq!(cols[3]["key"], "completed");
    assert_eq!(cols[3]["count"], 1);

    // 3. CALENDAR view grouped by due_date
    let (st, cal_view) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/views"),
        &owner,
        Some(json!({
            "name": "Release Calendar",
            "view_type": "calendar",
            "spec": { "date_field": "due_date", "include_completed": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cal_id = cal_view["data"]["view"]["id"].as_str().unwrap().to_owned();
    let (st, exec_cal) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{cal_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exec_cal["data"]["result"]["view_type"], "calendar");
    let buckets = exec_cal["data"]["result"]["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0]["date"], "2027-03-05");
    assert_eq!(buckets[0]["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        exec_cal["data"]["result"]["undated"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(exec_cal["data"]["result"]["undated"][0]["id"], t3_id);

    // 4. TIMELINE view
    let (st, tl_view) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/views"),
        &owner,
        Some(json!({
            "name": "Delivery Timeline",
            "view_type": "timeline",
            "spec": { "include_completed": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tl_id = tl_view["data"]["view"]["id"].as_str().unwrap().to_owned();
    let (st, exec_tl) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/views/{tl_id}/execute"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exec_tl["data"]["result"]["view_type"], "timeline");
    let tl_items = exec_tl["data"]["result"]["items"].as_array().unwrap();
    assert_eq!(tl_items.len(), 2);
    assert_eq!(tl_items[0]["start_date"], "2027-03-02");
    assert_eq!(tl_items[0]["end_date"], "2027-03-05");
    assert_eq!(
        exec_tl["data"]["result"]["unscheduled"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    h.state.events.flush().await;
}

#[derive(Clone)]
struct CapturedAttempt {
    sig: String,
    event: String,
    delivery: String,
    body: Vec<u8>,
}

#[derive(Default)]
struct CapturedWebhookReceiver {
    attempts: AtomicUsize,
    deliveries: Mutex<Vec<CapturedAttempt>>,
}

#[tokio::test]
async fn realtime_events_and_signed_webhook_retries_with_secret_redaction() {
    let mut h = setup().await;
    let owner = [("x-uuid", USER_A)];
    let viewer = [("x-uuid", USER_B)];

    let (_, ws_resp) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &owner,
        Some(json!({ "name": "Webhook Team" })),
    )
    .await;
    let ws_id = ws_resp["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Add USER_B as viewer -> viewer cannot register or list webhooks (403)
    json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/members"),
        &owner,
        Some(json!({ "user_uuid_id": USER_B, "member_role": "viewer" })),
    )
    .await;

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/webhooks"),
        &viewer,
        Some(json!({
            "name": "Unauthorized Hook",
            "url": "http://127.0.0.1:9999/hook",
            "events": ["task.created"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Start local Axum webhook receiver that returns 500 on attempt 1, then 200 on attempt 2
    let capture = Arc::new(CapturedWebhookReceiver::default());
    let receiver_state = capture.clone();
    let receiver_app = Router::new().route(
        "/hook",
        post(move |headers: HeaderMap, body: Bytes| {
            let state = receiver_state.clone();
            async move {
                let attempt = state.attempts.fetch_add(1, Ordering::SeqCst) + 1;
                let sig = headers
                    .get("X-Tasks-Signature")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                let ev = headers
                    .get("X-Tasks-Event")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                let delivery = headers
                    .get("X-Tasks-Delivery")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                state.deliveries.lock().unwrap().push(CapturedAttempt {
                    sig,
                    event: ev,
                    delivery,
                    body: body.to_vec(),
                });
                if attempt == 1 {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else {
                    StatusCode::OK
                }
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, receiver_app).await;
    });
    let hook_url = format!("http://{addr}/hook");

    // Register webhook as owner; signing_secret is returned ONCE
    let (st, created_wh) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/webhooks"),
        &owner,
        Some(json!({
            "name": "Local A2A Sink",
            "url": hook_url,
            "events": ["task.created"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let webhook_id = created_wh["data"]["webhook"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let signing_secret = created_wh["data"]["signing_secret"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(signing_secret.starts_with("whsec_"));

    // GET /webhooks must never expose signing_secret
    let (st, listed_wh) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/webhooks"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let serialized_list = listed_wh.to_string();
    assert!(!serialized_list.contains(&signing_secret));
    assert!(
        listed_wh["data"]["webhooks"][0]
            .get("signing_secret")
            .is_none()
    );

    // Create task -> triggers Redis PubSub event AND webhook delivery with retry on initial 500
    let (st, task_resp) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &owner,
        Some(json!({ "title": "Trigger Event Task" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_id = task_resp["data"]["task"]["id"].as_str().unwrap().to_owned();

    h.state.events.flush().await;

    // Assert Redis PubSub captured channel `tasks:events:{workspace_id}`
    let recorded = h.publisher.recorded();
    let expected_channel = workspace_events_channel(&ws_id);
    assert!(recorded.iter().any(|(ch, ev)| {
        ch == &expected_channel && ev.event_type == "task.created" && ev.resource_id == task_id
    }));

    // Assert webhook receiver got 2 attempts (initial 500, retry 200) with matching HMAC-SHA256
    assert_eq!(capture.attempts.load(Ordering::SeqCst), 2);
    let deliveries = capture.deliveries.lock().unwrap().clone();
    assert_eq!(deliveries.len(), 2);
    let attempt2 = &deliveries[1];
    assert_eq!(attempt2.event, "task.created");
    assert!(!attempt2.delivery.is_empty());
    assert_eq!(
        attempt2.sig,
        sign_payload_hmac_sha256(&signing_secret, &attempt2.body),
        "HMAC signature must match exact body bytes"
    );
    let parsed_body: Value = serde_json::from_slice(&attempt2.body).unwrap();
    assert_eq!(parsed_body["resource_id"], task_id);

    // Inspect recorded delivery log in DB via GET /deliveries
    let (st, deliv_resp) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/webhooks/{webhook_id}/deliveries"),
        &owner,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rows = deliv_resp["data"]["deliveries"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], "delivered");
    assert_eq!(rows[0]["attempt_count"], 2);
    assert_eq!(rows[0]["response_status"], 200);

    // Verify signing secret never leaked to log broadcast stream
    let redactor = logs::Redactor::new(&Settings::from_map(&HashMap::new()));
    assert_eq!(
        redactor.clean(&format!("secret={signing_secret}")),
        "secret=[redacted]"
    );
    while let Ok(line) = h.logs_rx.try_recv() {
        assert!(!line.contains(&signing_secret));
    }

    server_handle.abort();
}
