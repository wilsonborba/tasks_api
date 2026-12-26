use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use chrono::DateTime;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::db::Db,
        remote::{
            couchdb::MemoryDocumentStore,
            fsm::MemoryMediaStore,
            redis_cache::{CacheFuture, CacheStore, MemoryCache},
        },
    },
    domain::tasks::reminders::dispatch_due_reminders,
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";

struct SpyCache {
    inner: MemoryCache,
    invalidations: AtomicUsize,
}

impl SpyCache {
    fn new() -> Self {
        Self {
            inner: MemoryCache::new(),
            invalidations: AtomicUsize::new(0),
        }
    }
}

impl CacheStore for SpyCache {
    fn get<'a>(&'a self, key: &'a str) -> CacheFuture<'a, Option<String>> {
        self.inner.get(key)
    }

    fn set<'a>(&'a self, key: &'a str, value: &'a str, ttl_secs: u64) -> CacheFuture<'a, ()> {
        self.inner.set(key, value, ttl_secs)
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
    db: Arc<Db>,
    docs: Arc<MemoryDocumentStore>,
    cache: Arc<SpyCache>,
}

async fn setup() -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(SpyCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::from([
        (
            "SERVICE_APP_KEYS".into(),
            r#"{"certifications":"fixture-cert-key"}"#.into(),
        ),
        ("DATABASE_URL".into(), "sqlite::memory:".into()),
    ]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        db.clone(),
        docs.clone(),
        cache.clone(),
        media,
    ));

    Harness {
        app: router(state),
        db,
        docs,
        cache,
    }
}

async fn req_json(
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
    let body = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 128 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn schedule_endpoints_support_intervals_custom_dates_cycles_and_rollovers() {
    let h = setup().await;
    let (_, ws_b) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_b["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, task_b) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Recurring Review" })),
    )
    .await;
    let task_id = task_b["data"]["task"]["id"].as_str().unwrap().to_owned();

    // Invalid schedule rejected with 422 before CouchDB write.
    let (s_bad, _) = req_json(
        &h.app,
        "PUT",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        Some(json!({ "mode": "interval", "every_n": 0, "unit": "day" })),
    )
    .await;
    assert_eq!(s_bad, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(h.docs.len(), 0);

    // Every 15 days (after_completion).
    let inv_before = h.cache.invalidations.load(Ordering::SeqCst);
    let (s_set, b_set) = req_json(
        &h.app,
        "PUT",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "mode": "interval",
            "start_at": "2026-01-01T09:00:00+07:00",
            "every_n": 15,
            "unit": "day",
            "advance_mode": "after_completion"
        })),
    )
    .await;
    assert_eq!(s_set, StatusCode::OK);
    assert_eq!(b_set["data"]["next_due_at"], "2026-01-01T09:00:00+07:00");
    assert!(h.cache.invalidations.load(Ordering::SeqCst) > inv_before);

    let (s_comp, b_comp) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/complete-occurrence"),
        &[("x-uuid", USER_A)],
        Some(json!({ "completed_at": "2026-01-05T10:00:00+07:00" })),
    )
    .await;
    assert_eq!(s_comp, StatusCode::OK);
    assert_eq!(b_comp["data"]["next_due_at"], "2026-01-20T10:00:00+07:00");
    assert_eq!(b_comp["data"]["task"]["status"], "todo");

    // Custom dates (Jan 20, Mar 4, Jul 26).
    let (s_cd, b_cd) = req_json(
        &h.app,
        "PUT",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "mode": "custom_dates",
            "start_at": "2027-01-01T09:00:00+07:00",
            "custom_dates": ["2027-01-20", "2027-03-04", "2027-07-26"],
            "repeat_yearly": false
        })),
    )
    .await;
    assert_eq!(s_cd, StatusCode::OK);
    assert_eq!(b_cd["data"]["next_due_at"], "2027-01-20T09:00:00+07:00");

    let (_, b_cd2) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/complete-occurrence"),
        &[("x-uuid", USER_A)],
        Some(json!({ "completed_at": "2027-01-20T12:00:00+07:00" })),
    )
    .await;
    assert_eq!(b_cd2["data"]["next_due_at"], "2027-03-04T09:00:00+07:00");

    // Variable cycle [1, 3, 7, 15].
    let (s_cyc, b_cyc) = req_json(
        &h.app,
        "PUT",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "mode": "custom_cycle",
            "start_at": "2027-01-01T09:00:00+07:00",
            "cycle_offsets": [1, 3, 7, 15],
            "loop_mode": "restart"
        })),
    )
    .await;
    assert_eq!(s_cyc, StatusCode::OK);
    assert_eq!(b_cyc["data"]["next_due_at"], "2027-01-02T09:00:00+07:00");

    let (_, b_cyc1) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/complete-occurrence"),
        &[("x-uuid", USER_A)],
        Some(json!({ "completed_at": "2027-01-02T10:00:00+07:00" })),
    )
    .await;
    assert_eq!(b_cyc1["data"]["next_due_at"], "2027-01-05T09:00:00+07:00");
    assert_eq!(b_cyc1["data"]["schedule"]["cycle_index"], 1);

    // GET schedule returns persisted state; none mode clears next_due_at.
    let (sg, bg) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sg, StatusCode::OK);
    assert_eq!(bg["data"]["schedule"]["mode"], "custom_cycle");

    let (sn, bn) = req_json(
        &h.app,
        "PUT",
        &format!("/tasks/{task_id}/schedule"),
        &[("x-uuid", USER_A)],
        Some(json!({ "mode": "none" })),
    )
    .await;
    assert_eq!(sn, StatusCode::OK);
    assert_eq!(bn["data"]["next_due_at"], Value::Null);
}

#[tokio::test]
async fn task_horizons_filter_unified_and_workspace_lists() {
    let h = setup().await;
    let (_, ws_b) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_b["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Invalid horizon -> 422.
    let (s_bad, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Bad horizon", "horizon": "decade" })),
    )
    .await;
    assert_eq!(s_bad, StatusCode::UNPROCESSABLE_ENTITY);

    let (s1, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "Weekly Plan",
            "horizon": "week",
            "horizon_key": "2026-W52"
        })),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED);

    let (_, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "Semester Goal Task",
            "horizon": "semester",
            "horizon_key": "2026-H2"
        })),
    )
    .await;

    let (sw, bw) = req_json(
        &h.app,
        "GET",
        "/tasks?horizon=week&horizon_key=2026-W52",
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sw, StatusCode::OK);
    assert_eq!(bw["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(bw["data"]["items"][0]["title"], "Weekly Plan");

    let (ss, bs) = req_json(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/tasks?horizon=semester"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(ss, StatusCode::OK);
    assert_eq!(bs["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(bs["data"]["items"][0]["horizon_key"], "2026-H2");
}

#[tokio::test]
async fn reminders_and_alarms_dispatch_snooze_and_dismiss_without_scanning_couchdb() {
    let h = setup().await;
    let (_, ws_b) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_b["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, task_b) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Take medication" })),
    )
    .await;
    let task_id = task_b["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (sr1, br1) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/reminders"),
        &[("x-uuid", USER_A)],
        Some(json!({ "remind_at": "2026-12-26T08:00:00Z", "kind": "alarm" })),
    )
    .await;
    assert_eq!(sr1, StatusCode::CREATED);
    let rem1_id = br1["data"]["reminder"]["id"].as_str().unwrap().to_owned();

    let (sr2, br2) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/reminders"),
        &[("x-uuid", USER_A)],
        Some(json!({ "remind_at": "2026-12-26T12:00:00Z", "kind": "notification" })),
    )
    .await;
    assert_eq!(sr2, StatusCode::CREATED);
    let rem2_id = br2["data"]["reminder"]["id"].as_str().unwrap().to_owned();

    // Due query at 09:00Z returns only rem1; certifications caller cannot see it.
    let (sdue, bdue) = req_json(
        &h.app,
        "GET",
        "/reminders/due?as_of=2026-12-26T09:00:00Z",
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sdue, StatusCode::OK);
    assert_eq!(bdue["data"]["reminders"].as_array().unwrap().len(), 1);
    assert_eq!(bdue["data"]["reminders"][0]["id"], rem1_id);

    let (scert, bcert) = req_json(
        &h.app,
        "GET",
        "/reminders/due?as_of=2026-12-26T09:00:00Z",
        &[("authorization", "Bearer fixture-cert-key")],
        None,
    )
    .await;
    assert_eq!(scert, StatusCode::OK);
    assert_eq!(bcert["data"]["reminders"].as_array().unwrap().len(), 0);

    // Dispatcher runs purely on SQL without touching CouchDB (simulate CouchDB down).
    h.docs.set_fail_puts(true);
    let mut dispatched_ids = Vec::new();
    let fired = dispatch_due_reminders(
        &h.db,
        DateTime::parse_from_rfc3339("2026-12-26T09:00:00Z")
            .unwrap()
            .into(),
        |r| dispatched_ids.push(r.id.clone()),
    )
    .await
    .unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(dispatched_ids, vec![rem1_id.clone()]);

    // Re-running dispatcher at 09:00Z does not re-fire rem1.
    let fired_again = dispatch_due_reminders(
        &h.db,
        DateTime::parse_from_rfc3339("2026-12-26T09:00:00Z")
            .unwrap()
            .into(),
        |_| {},
    )
    .await
    .unwrap();
    assert!(fired_again.is_empty());

    // Snooze rem1 to 10:00Z -> fires again at 10:05Z.
    let (ssnooze, bsnooze) = req_json(
        &h.app,
        "PATCH",
        &format!("/reminders/{rem1_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "status": "snoozed", "remind_at": "2026-12-26T10:00:00Z" })),
    )
    .await;
    assert_eq!(ssnooze, StatusCode::OK);
    assert_eq!(bsnooze["data"]["reminder"]["status"], "snoozed");

    let fired_snoozed = dispatch_due_reminders(
        &h.db,
        DateTime::parse_from_rfc3339("2026-12-26T10:05:00Z")
            .unwrap()
            .into(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(fired_snoozed.len(), 1);
    assert_eq!(fired_snoozed[0].id, rem1_id);

    // Dismiss rem2 -> does not fire at 13:00Z.
    let (sdis, _) = req_json(
        &h.app,
        "PATCH",
        &format!("/reminders/{rem2_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "status": "dismissed" })),
    )
    .await;
    assert_eq!(sdis, StatusCode::OK);

    let fired_after_dismiss = dispatch_due_reminders(
        &h.db,
        DateTime::parse_from_rfc3339("2026-12-26T13:00:00Z")
            .unwrap()
            .into(),
        |_| {},
    )
    .await
    .unwrap();
    assert!(fired_after_dismiss.is_empty());

    // Delete rem2.
    let (sdel, _) = req_json(
        &h.app,
        "DELETE",
        &format!("/reminders/{rem2_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sdel, StatusCode::OK);

    let (slist, blist) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/reminders"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(slist, StatusCode::OK);
    assert_eq!(blist["data"]["reminders"].as_array().unwrap().len(), 1);
}
