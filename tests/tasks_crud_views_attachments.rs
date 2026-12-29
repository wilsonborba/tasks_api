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

struct TestHarness {
    app: Router,
    docs: Arc<MemoryDocumentStore>,
    cache: Arc<SpyCache>,
    media: Arc<MemoryMediaStore>,
}

async fn setup_harness() -> TestHarness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();

    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(SpyCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::from([
        (
            "SERVICE_APP_KEYS".into(),
            r#"{"annotations":"fixture-ann-key","certifications":"fixture-cert-key"}"#.into(),
        ),
        ("DATABASE_URL".into(), "sqlite::memory:".into()),
    ]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        db,
        docs.clone(),
        cache.clone(),
        media.clone(),
    ));

    TestHarness {
        app: router(state),
        docs,
        cache,
        media,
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
    let val: Value = serde_json::from_slice(&bytes).unwrap();
    (status, val)
}

#[tokio::test]
async fn minimal_create_status_transitions_and_revision_conflict() {
    let h = setup_harness().await;

    // Auto-create personal workspace.
    let (_, ws_body) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Minimal title-only create auto-assigns default Tasks inbox list and sets provenance.
    let (sc, bc) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Buy milk" })),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED);
    let task = &bc["data"]["task"];
    let task_id = task["id"].as_str().unwrap().to_owned();
    assert_eq!(task["title"], "Buy milk");
    assert_eq!(task["status"], "todo");
    assert_eq!(task["revision"], 1);
    assert_eq!(task["owner_app_id"], "tasks");
    assert_eq!(task["created_via_app_id"], "tasks");
    assert_eq!(task["actor_type"], "human");
    assert_eq!(task["actor_id"], USER_A);
    assert!(task["list_id"].as_str().is_some());
    assert_eq!(task["has_body"], false);
    assert_eq!(h.docs.len(), 0);

    // Invalid status is rejected with 422.
    let (s_bad_st, _) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "status": "archived" })),
    )
    .await;
    assert_eq!(s_bad_st, StatusCode::UNPROCESSABLE_ENTITY);

    // Valid status transitions across all 5 states; completed sets completed_at and leaving clears it.
    let mut current_rev = 1i64;
    for st in ["idea", "in_progress", "completed", "cancelled", "todo"] {
        let (su, bu) = req_json(
            &h.app,
            "PATCH",
            &format!("/tasks/{task_id}"),
            &[("x-uuid", USER_A)],
            Some(json!({ "status": st, "revision": current_rev })),
        )
        .await;
        assert_eq!(su, StatusCode::OK);
        current_rev += 1;
        assert_eq!(bu["data"]["task"]["status"], st);
        assert_eq!(bu["data"]["task"]["revision"], current_rev);
        if st == "completed" {
            assert!(bu["data"]["task"]["completed_at"].as_str().is_some());
        } else {
            assert_eq!(bu["data"]["task"]["completed_at"], Value::Null);
        }
    }

    // Stale revision returns 409 revision_conflict with structured Rule 28 details.
    let (s_conf, b_conf) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Stale write", "revision": 2 })),
    )
    .await;
    assert_eq!(s_conf, StatusCode::CONFLICT);
    assert_eq!(b_conf["message"]["code"], "revision_conflict");
    assert_eq!(b_conf["message"]["details"]["submitted_revision"], 2);
    assert_eq!(
        b_conf["message"]["details"]["current_revision"],
        current_rev
    );
}

#[tokio::test]
async fn multilevel_subtasks_cycle_rejection_and_couchdb_body_hydration() {
    let h = setup_harness().await;
    let (_, ws_body) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Root task with validated CouchDB description and checklist.
    let (s1, b1) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "Root Task",
            "description": "Detailed task specification",
            "checklist": [
                { "id": "c1", "title": "Draft", "completed": true },
                { "id": "c2", "title": "Review", "completed": false }
            ]
        })),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED);
    let root_id = b1["data"]["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(b1["data"]["task"]["has_body"], true);
    assert_eq!(h.docs.len(), 1);

    // Child and grandchild subtasks.
    let (_, b2) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Child Task", "parent_task_id": root_id })),
    )
    .await;
    let child_id = b2["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (s3, b3) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Grandchild Task", "parent_task_id": child_id })),
    )
    .await;
    assert_eq!(s3, StatusCode::CREATED);
    let grandchild_id = b3["data"]["task"]["id"].as_str().unwrap().to_owned();

    // Reparenting root under grandchild creates a cycle -> 422 subtask_cycle.
    let (s_cyc, b_cyc) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{root_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "parent_task_id": grandchild_id })),
    )
    .await;
    assert_eq!(s_cyc, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b_cyc["message"]["code"], "subtask_cycle");

    // Self-parenting -> 422 subtask_cycle.
    let (s_self, b_self) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{root_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "parent_task_id": root_id })),
    )
    .await;
    assert_eq!(s_self, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b_self["message"]["code"], "subtask_cycle");

    // GET /tasks/{root_id} hydrates CouchDB description and checklist.
    let (sg, bg) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{root_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sg, StatusCode::OK);
    assert_eq!(
        bg["data"]["task"]["description"],
        "Detailed task specification"
    );
    assert_eq!(bg["data"]["task"]["checklist"].as_array().unwrap().len(), 2);

    // List projection stays thin (no description or checklist keys).
    let (sl, bl) = req_json(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sl, StatusCode::OK);
    let item = &bl["data"]["items"][0];
    assert!(item.get("description").is_none());
    assert!(item.get("checklist").is_none());
}

#[tokio::test]
async fn smart_views_cursor_pagination_cross_app_isolation_and_redis_cache() {
    let h = setup_harness().await;

    let (_, ws_body) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let personal_ws = ws_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Provision a certifications app workspace and create a task there (isolated from personal).
    let (_, cert_ws_body) = req_json(
        &h.app,
        "POST",
        "/workspaces",
        &[("authorization", "Bearer fixture-cert-key")],
        Some(json!({ "name": "Cert Workspace", "kind": "app" })),
    )
    .await;
    let cert_ws = cert_ws_body["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{cert_ws}/tasks"),
        &[("authorization", "Bearer fixture-cert-key")],
        Some(json!({ "title": "Cert Only Task", "is_important": true })),
    )
    .await;

    // Create 4 tasks in USER_A personal workspace covering smart views.
    let (_, t1_b) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "My Day Task",
            "my_day_date": "2026-12-26",
            "due_date": "2026-12-26"
        })),
    )
    .await;
    let t1_id = t1_b["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, t2_b) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "Important Suggestion",
            "is_important": true,
            "due_date": "2026-12-25"
        })),
    )
    .await;
    let t2_id = t2_b["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "title": "Completed Task",
            "status": "completed"
        })),
    )
    .await;

    let (_, _) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Plain Inbox Task" })),
    )
    .await;

    // Assign t2 to USER_A for assigned_to_me smart view.
    let (sa, _) = req_json(
        &h.app,
        "POST",
        &format!("/tasks/{t2_id}/assignees"),
        &[("x-uuid", USER_A)],
        Some(json!({ "actor_type": "human", "actor_id": USER_A })),
    )
    .await;
    assert_eq!(sa, StatusCode::OK);

    // My Day + suggestions.
    let (smd, bmd) = req_json(
        &h.app,
        "GET",
        "/tasks?view=my_day&date=2026-12-26&include_suggestions=true",
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(smd, StatusCode::OK);
    assert_eq!(bmd["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(bmd["data"]["items"][0]["id"], t1_id);
    assert_eq!(bmd["data"]["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(bmd["data"]["suggestions"][0]["id"], t2_id);

    // Important, Planned, Assigned to Me, Inbox, Completed views.
    for (view, expected_count) in [
        ("important", 1),
        ("planned", 2),
        ("assigned_to_me", 1),
        ("inbox", 4),
        ("completed", 1),
    ] {
        let (sv, bv) = req_json(
            &h.app,
            "GET",
            &format!("/tasks?view={view}"),
            &[("x-uuid", USER_A)],
            None,
        )
        .await;
        assert_eq!(sv, StatusCode::OK);
        assert_eq!(
            bv["data"]["items"].as_array().unwrap().len(),
            expected_count,
            "unexpected item count for view={view}"
        );
    }

    // Cursor pagination over 4 tasks (limit=2 -> 2 pages of 2).
    let (_, p1) = req_json(&h.app, "GET", "/tasks?limit=2", &[("x-uuid", USER_A)], None).await;
    assert_eq!(p1["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(p1["data"]["has_more"], true);
    let cursor = p1["data"]["next_cursor"].as_str().unwrap();

    let (_, p2) = req_json(
        &h.app,
        "GET",
        &format!("/tasks?limit=2&cursor={cursor}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(p2["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(p2["data"]["has_more"], false);

    // Redis cache hit on repeated identical query, then invalidated on write.
    let sets_before = h.cache.sets.load(Ordering::SeqCst);
    let hits_before = h.cache.hits.load(Ordering::SeqCst);
    let (_, _) = req_json(
        &h.app,
        "GET",
        &format!("/workspaces/{personal_ws}/tasks?limit=10"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(h.cache.sets.load(Ordering::SeqCst), sets_before + 1);
    let (_, _) = req_json(
        &h.app,
        "GET",
        &format!("/workspaces/{personal_ws}/tasks?limit=10"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(h.cache.hits.load(Ordering::SeqCst), hits_before + 1);

    let inv_before = h.cache.invalidations.load(Ordering::SeqCst);
    let (_, _) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{t1_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Updated My Day Task" })),
    )
    .await;
    assert!(h.cache.invalidations.load(Ordering::SeqCst) > inv_before);

    // Cross-app isolation on GET /tasks: certifications sees only its own 1 task.
    let (sc, bc) = req_json(
        &h.app,
        "GET",
        "/tasks",
        &[("authorization", "Bearer fixture-cert-key")],
        None,
    )
    .await;
    assert_eq!(sc, StatusCode::OK);
    let cert_items = bc["data"]["items"].as_array().unwrap();
    assert_eq!(cert_items.len(), 1);
    assert_eq!(cert_items[0]["title"], "Cert Only Task");
}

#[tokio::test]
async fn fsm_attachments_upload_download_delete_and_authorization() {
    let h = setup_harness().await;

    let (_, ws_body) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let ws_id = ws_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, task_body) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Attachment Task" })),
    )
    .await;
    let task_id = task_body["data"]["task"]["id"].as_str().unwrap().to_owned();

    // Multipart upload.
    let boundary = "----tasksboundary123";
    let multipart_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\nContent-Type: text/plain\r\n\r\nhello fsm attachment\r\n--{boundary}--\r\n"
    );
    let upload_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/tasks/{task_id}/attachments"))
                .header("x-uuid", USER_A)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let upload_bytes = to_bytes(upload_resp.into_body(), 16_384).await.unwrap();
    let upload_json: Value = serde_json::from_slice(&upload_bytes).unwrap();
    assert!(upload_json["data"]["attachment"].get("fsm_key").is_none());
    let att_id = upload_json["data"]["attachment"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(upload_json["data"]["attachment"]["filename"], "notes.txt");
    assert_eq!(upload_json["data"]["attachment"]["size_bytes"], 20);

    // Non-member USER_B is denied read/download/delete.
    let (s_forb, _) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/attachments"),
        &[("x-uuid", USER_B)],
        None,
    )
    .await;
    assert_eq!(s_forb, StatusCode::FORBIDDEN);

    let dl_forb = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/attachments/{att_id}"))
                .header("x-uuid", USER_B)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl_forb.status(), StatusCode::FORBIDDEN);

    // Owner downloads exact bytes.
    let dl_ok = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/attachments/{att_id}"))
                .header("x-uuid", USER_A)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl_ok.status(), StatusCode::OK);
    assert_eq!(dl_ok.headers()[header::CONTENT_TYPE], "text/plain");
    let dl_bytes = to_bytes(dl_ok.into_body(), 16_384).await.unwrap();
    assert_eq!(&dl_bytes[..], b"hello fsm attachment");

    // Delete removes metadata and FSM blob.
    let (s_del, _) = req_json(
        &h.app,
        "DELETE",
        &format!("/attachments/{att_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(s_del, StatusCode::OK);

    let (s_list_after, b_list_after) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/attachments"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(s_list_after, StatusCode::OK);
    assert_eq!(
        b_list_after["data"]["attachments"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // Verify MemoryMediaStore has 0 blobs remaining.
    assert!(h.media.is_empty());
}

#[tokio::test]
async fn moving_parent_task_across_workspaces_cascades_subtasks_and_grandchildren() {
    let h = setup_harness().await;

    let (_, ws_body) = req_json(&h.app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let personal_ws = ws_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st_team, team_body) = req_json(
        &h.app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_A)],
        Some(json!({ "name": "Second Workspace", "kind": "team" })),
    )
    .await;
    assert_eq!(st_team, StatusCode::CREATED);
    let team_ws = team_body["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, parent_body) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Pay bills" })),
    )
    .await;
    let parent_id = parent_body["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, child_body) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Pay rent", "parent_task_id": parent_id })),
    )
    .await;
    let child_id = child_body["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, grand_body) = req_json(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Download receipt", "parent_task_id": child_id })),
    )
    .await;
    let grand_id = grand_body["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Move parent from personal_ws -> team_ws.
    let (s_move, moved_body) = req_json(
        &h.app,
        "PATCH",
        &format!("/tasks/{parent_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "workspace_id": team_ws })),
    )
    .await;
    assert_eq!(s_move, StatusCode::OK, "{moved_body}");
    let dest_list_id = moved_body["data"]["task"]["list_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Both child and grandchild must now live in team_ws with the same list_id.
    let (s_sub, sub_body) = req_json(
        &h.app,
        "GET",
        &format!("/workspaces/{team_ws}/tasks?parent_task_id={parent_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(s_sub, StatusCode::OK);
    let sub_items = sub_body["data"]["items"].as_array().unwrap();
    assert_eq!(sub_items.len(), 1);
    assert_eq!(sub_items[0]["id"], child_id);
    assert_eq!(sub_items[0]["workspace_id"], team_ws);
    assert_eq!(sub_items[0]["list_id"], dest_list_id);

    let (s_grand, grand_after) = req_json(
        &h.app,
        "GET",
        &format!("/tasks/{grand_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(s_grand, StatusCode::OK);
    assert_eq!(grand_after["data"]["task"]["workspace_id"], team_ws);
    assert_eq!(grand_after["data"]["task"]["list_id"], dest_list_id);
}
