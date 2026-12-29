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
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::db::Db,
        remote::{
            couchdb::{DocumentStore, MemoryDocumentStore},
            fsm::MemoryMediaStore,
            redis_cache::{CacheFuture, CacheStore, MemoryCache},
        },
    },
    domain::tasks::draft_expiry::expire_stale_drafts,
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";
const ANN_KEY: &str = "ann-test-key";
const CERT_KEY: &str = "cert-test-key";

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

async fn setup_with_flags(ttl_days: Option<&str>, allow_complex: bool) -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(SpyCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let mut vars = HashMap::from([(
        "SERVICE_APP_KEYS".into(),
        format!(r#"{{"annotations":"{ANN_KEY}","certifications":"{CERT_KEY}"}}"#),
    )]);
    if let Some(ttl) = ttl_days {
        vars.insert("DRAFT_TTL_DAYS".into(), ttl.to_owned());
    }
    if allow_complex {
        vars.insert("ALLOW_COMPLEX_AI_DRAFTS".into(), "true".into());
    }
    let settings = Settings::from_map(&vars);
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

async fn json_req(
    app: &Router,
    method: &str,
    path: &str,
    user: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(u) = user {
        builder = builder.header("x-uuid", u);
    }
    if let Some(b) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {b}"));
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
async fn ai_drafts_sync_capability_gate_partial_apply_discard_and_expiry_work() {
    let h = setup_with_flags(None, false).await;

    // 1. Capability gate blocks complex draft generation unless enabled in settings.
    for kind in ["milestones", "workspaces", "structured_projects"] {
        let (st, err_json) = json_req(
            &h.app,
            "POST",
            "/drafts",
            Some(USER_A),
            Some(ANN_KEY),
            Some(json!({
                "draft_kind": kind,
                "model_id": "cortex-t0",
                "items": [{ "title": "Should be gated" }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(
            err_json["message"]["code"],
            "complex_draft_generation_disabled"
        );
    }
    assert_eq!(h.docs.len(), 0);

    // 2. Schema guardrail rejects malformed proposal BEFORE any CouchDB write.
    let (st, err_json) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "draft_kind": "simple_tasks",
            "model_id": "cortex-t0",
            "source_note_id": "note-123",
            "items": [{ "title": "Bad date item", "suggested_due_date": "not-a-date" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err_json["message"]["code"], "validation_failed");
    assert_eq!(h.docs.len(), 0);

    // 3. Annotations creates a synchronized multi-item draft for USER_A.
    let (st, created_json) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "draft_kind": "simple_tasks",
            "model_id": "cortex-t0",
            "source_note_id": "note-abc-1",
            "source_excerpt": "Meeting follow-ups",
            "items": [
                {
                    "title": "Skip this item",
                    "description": "Low priority note",
                    "confidence": 0.65
                },
                {
                    "title": "Send Q1 security report",
                    "description": "Attach signed checklist",
                    "suggested_start_date": "2027-01-10",
                    "suggested_due_date": "2027-01-12",
                    "confidence": 0.94,
                    "priority": 1,
                    "is_important": true
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let draft_1_id = created_json["data"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(created_json["data"]["draft"]["owner_app_id"], "annotations");
    assert_eq!(created_json["data"]["draft"]["status"], "pending_review");
    let exp_1 = DateTime::parse_from_rfc3339(
        created_json["data"]["draft"]["expires_at"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(exp_1 > Utc::now() + Duration::days(6));

    // 4. Cross-app sync and ownership isolation:
    // - Same user in `tasks` sees it in GET /drafts and GET /drafts/{id}.
    // - Another app (`certifications`) or another user (`USER_B`) is denied 403.
    let (st, list_in_tasks) = json_req(&h.app, "GET", "/drafts", Some(USER_A), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_in_tasks["data"]["drafts"].as_array().unwrap().len(), 1);

    let (st, detail_in_tasks) = json_req(
        &h.app,
        "GET",
        &format!("/drafts/{draft_1_id}"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        detail_in_tasks["data"]["draft"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/drafts/{draft_1_id}"),
        Some(USER_A),
        Some(CERT_KEY),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/drafts/{draft_1_id}"),
        Some(USER_B),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. User edits the draft from `tasks` before applying.
    let (st, edited_json) = json_req(
        &h.app,
        "PATCH",
        &format!("/drafts/{draft_1_id}"),
        Some(USER_A),
        None,
        Some(json!({
            "items": [
                { "title": "Draft item 0 (leave out)" },
                {
                    "title": "Send Q1 security report (revised)",
                    "description": "Attach signed checklist and summary",
                    "suggested_start_date": "2027-01-10",
                    "suggested_due_date": "2027-01-14",
                    "confidence": 0.98,
                    "priority": 2,
                    "is_important": true
                }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        edited_json["data"]["draft"]["items"][1]["title"],
        "Send Q1 security report (revised)"
    );

    // Provision an `annotations` app workspace where USER_A is a member and verify partial apply.
    let (_, ann_ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({ "name": "Annotations Workspace", "kind": "app" })),
    )
    .await;
    let ann_ws_id = ann_ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ann_ws_id}/members"),
        None,
        Some(ANN_KEY),
        Some(json!({ "user_uuid_id": USER_A, "member_role": "member" })),
    )
    .await;

    // Partial apply: select ONLY index 1.
    let before_inv = h.cache.invalidations.load(Ordering::SeqCst);
    let (st, apply_res) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_1_id}/apply"),
        Some(USER_A),
        None,
        Some(json!({
            "workspace_id": ann_ws_id,
            "selected_indices": [1]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(apply_res["data"]["draft"]["status"], "applied");
    let created_tasks = apply_res["data"]["created_tasks"].as_array().unwrap();
    assert_eq!(created_tasks.len(), 1);
    assert_eq!(
        created_tasks[0]["title"],
        "Send Q1 security report (revised)"
    );
    assert_eq!(created_tasks[0]["due_date"], "2027-01-14");
    assert_eq!(created_tasks[0]["workspace_id"], ann_ws_id);
    assert_eq!(created_tasks[0]["owner_app_id"], "annotations");
    assert_eq!(created_tasks[0]["created_via_app_id"], "tasks");
    let ext_links = apply_res["data"]["external_links"].as_array().unwrap();
    assert_eq!(ext_links.len(), 1);
    assert_eq!(ext_links[0]["source_app"], "annotations");
    assert_eq!(ext_links[0]["resource_type"], "note");
    assert_eq!(ext_links[0]["resource_id"], "note-abc-1");
    assert!(h.cache.invalidations.load(Ordering::SeqCst) > before_inv);

    // Re-applying an applied draft fails cleanly with 409.
    let (st, err_json) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_1_id}/apply"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err_json["message"]["code"], "draft_already_resolved");

    // 6. Full apply on a second draft without `selected_indices` or `workspace_id`.
    let (st, draft_2_json) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "model_id": "cortex-t0",
            "source_note_id": "note-full-2",
            "items": [
                { "title": "Full item A" },
                { "title": "Full item B" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let draft_2_id = draft_2_json["data"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, full_apply) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_2_id}/apply"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        full_apply["data"]["created_tasks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        full_apply["data"]["external_links"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 7. Discard flow marks draft `discarded` and blocks subsequent apply (409).
    let (_, draft_3_json) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        None,
        Some(json!({
            "model_id": "cortex-t0",
            "title": "Single shorthand draft to discard"
        })),
    )
    .await;
    let draft_3_id = draft_3_json["data"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, discarded_json) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_3_id}/discard"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(discarded_json["data"]["draft"]["status"], "discarded");

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_3_id}/apply"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 8. 7-day auto-expiry worker cleans up untouched pending drafts + their CouchDB documents.
    let (_, draft_exp_json) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "model_id": "cortex-t0",
            "source_note_id": "note-stale",
            "items": [{ "title": "Stale unreviewed draft" }]
        })),
    )
    .await;
    let draft_exp_id = draft_exp_json["data"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stale_doc_id: String =
        sqlx::query_scalar("SELECT couch_doc_id FROM ai_task_drafts WHERE id = $1")
            .bind(&draft_exp_id)
            .fetch_one(&h.db.pool)
            .await
            .unwrap();
    assert!(h.docs.get_doc(&stale_doc_id).await.unwrap().is_some());

    // At +6 days: not yet expired.
    let still_pending =
        expire_stale_drafts(&h.db, Some(h.docs.as_ref()), Utc::now() + Duration::days(6))
            .await
            .unwrap();
    assert!(still_pending.is_empty());

    // At +8 days: expires `draft_exp_id` and removes its CouchDB document.
    let expired = expire_stale_drafts(&h.db, Some(h.docs.as_ref()), Utc::now() + Duration::days(8))
        .await
        .unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].id, draft_exp_id);
    assert_eq!(expired[0].status, "expired");
    assert!(h.docs.get_doc(&stale_doc_id).await.unwrap().is_none());

    let (st, get_exp) = json_req(
        &h.app,
        "GET",
        &format!("/drafts/{draft_exp_id}"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(get_exp["data"]["draft"]["status"], "expired");

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_exp_id}/apply"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 9. Configured TTL + enabled complex draft flag work cleanly.
    let h_cfg = setup_with_flags(Some("14"), true).await;
    let (st, complex_ok) = json_req(
        &h_cfg.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "draft_kind": "milestones",
            "model_id": "cortex-t0",
            "items": [{ "title": "Feature-flagged draft" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let exp_14 =
        DateTime::parse_from_rfc3339(complex_ok["data"]["draft"]["expires_at"].as_str().unwrap())
            .unwrap();
    assert!(exp_14 > Utc::now() + Duration::days(13));
}

#[tokio::test]
async fn ai_catalog_paginated_search_and_v3_hierarchy_apply() {
    let h = setup_with_flags(None, false).await;

    // 1. Seed user's Personal workspace, Project, List, Role, Goal, and existing Parent Task + Subtask.
    let (st, ws_list) = json_req(&h.app, "GET", "/workspaces", Some(USER_A), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let personal_ws = ws_list["data"]["workspaces"][0]["id"].as_str().unwrap().to_owned();

    let (st, proj_res) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/projects"),
        Some(USER_A),
        None,
        Some(json!({ "name": "Home Finance", "key_prefix": "FIN" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let proj_id = proj_res["data"]["project"]["id"].as_str().unwrap().to_owned();

    let (st, list_res) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/lists"),
        Some(USER_A),
        None,
        Some(json!({ "name": "Monthly Bills", "project_id": proj_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let list_id = list_res["data"]["list"]["id"].as_str().unwrap().to_owned();

    let (st, role_res) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Husband", "description": "Household and bills" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let role_id = role_res["data"]["role"]["id"].as_str().unwrap().to_owned();

    let (st, goal_res) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({ "title": "Zero Late Bills 2027", "horizon": "year", "horizon_key": "2027" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let goal_id = goal_res["data"]["goal"]["id"].as_str().unwrap().to_owned();

    let (st, parent_res) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Pay bills", "project_id": proj_id, "list_id": list_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let parent_id = parent_res["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (st, child_res) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Pay rent", "parent_task_id": parent_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let child_id = child_res["data"]["task"]["id"].as_str().unwrap().to_owned();

    // 2. GET /drafts/catalog returns complete closed catalog (works from annotations A2A with USER_A x-uuid).
    let (st, cat) = json_req(&h.app, "GET", "/drafts/catalog", Some(USER_A), Some(ANN_KEY), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(cat["data"]["projects"].as_array().unwrap().iter().any(|p| p["id"] == proj_id));
    assert!(cat["data"]["lists"].as_array().unwrap().iter().any(|l| l["id"] == list_id));
    assert!(cat["data"]["roles"].as_array().unwrap().iter().any(|r| r["id"] == role_id));
    assert!(cat["data"]["goals"].as_array().unwrap().iter().any(|g| g["id"] == goal_id));
    assert!(cat["data"]["parent_tasks"].as_array().unwrap().iter().any(|t| t["id"] == parent_id));

    // 3. GET /tasks/search supports query, pagination, and excludes self + descendants to prevent cycles.
    let (st, srch) = json_req(
        &h.app,
        "GET",
        &format!("/tasks/search?q=Pay&exclude_task_id={parent_id}&limit=10"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let srch_items = srch["data"]["items"].as_array().unwrap();
    assert!(!srch_items.iter().any(|t| t["id"] == parent_id || t["id"] == child_id));

    let (st, srch_ok) = json_req(
        &h.app,
        "GET",
        "/tasks/search?q=Pay&limit=1",
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(srch_ok["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(srch_ok["data"]["has_more"], true);
    assert_eq!(srch_ok["data"]["next_cursor"], "1");

    // 4. Create v3 draft with 1-level subtasks, per-item container/role/goal targets, and link_candidates.
    let (st, draft_res) = json_req(
        &h.app,
        "POST",
        "/drafts",
        Some(USER_A),
        Some(ANN_KEY),
        Some(json!({
            "draft_kind": "simple_tasks",
            "model_id": "cortex-t0",
            "source_note_id": "note-finance-001",
            "items": [{
                "title": "Settle January Utilities",
                "description": "Electricity and water before Friday",
                "suggested_due_date": "2027-01-08",
                "priority": 2,
                "is_important": true,
                "subtasks": [
                    { "title": "Pay electricity bill", "suggested_due_date": "2027-01-08", "priority": 2 },
                    { "title": "Pay water bill" }
                ],
                "target_workspace_id": personal_ws,
                "target_project_id": proj_id,
                "target_list_id": list_id,
                "role_ids": [role_id],
                "goal_ids": [goal_id],
                "link_confidence": 0.89,
                "link_reason": "Matched existing list 'Monthly Bills' (89%)",
                "link_candidates": [{
                    "entity_type": "parent_task",
                    "entity_id": parent_id,
                    "label": "Pay bills",
                    "breadcrumb": "Personal > Home Finance > Monthly Bills",
                    "workspace_id": personal_ws,
                    "project_id": proj_id,
                    "list_id": list_id,
                    "score": 0.68
                }]
            }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "draft create failed: {draft_res}");
    let draft_id = draft_res["data"]["draft"]["id"].as_str().unwrap().to_owned();
    assert_eq!(draft_res["data"]["draft"]["schema_version"], 3);

    // 5. Apply draft and verify parent task + 2 child subtasks + role binding + goal link all created!
    let (st, apply_res) = json_req(
        &h.app,
        "POST",
        &format!("/drafts/{draft_id}/apply"),
        Some(USER_A),
        None,
        Some(json!({ "selected_indices": [0] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "apply failed: {apply_res}");
    let created = apply_res["data"]["created_tasks"].as_array().unwrap();
    assert_eq!(created.len(), 3); // 1 parent + 2 subtasks!
    let created_parent_id = created[0]["id"].as_str().unwrap();
    assert_eq!(created[0]["workspace_id"], personal_ws);
    assert_eq!(created[0]["project_id"], proj_id);
    assert_eq!(created[0]["list_id"], list_id);
    assert_eq!(created[1]["parent_task_id"], created_parent_id);
    assert_eq!(created[2]["parent_task_id"], created_parent_id);

    // Verify role binding and goal link persisted
    let (st, bindings) = json_req(&h.app, "GET", "/roles/bindings", Some(USER_A), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        bindings["data"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["target_type"] == "task" && b["target_id"] == created_parent_id && b["user_role_id"] == role_id)
    );

    let (st, glinks) = json_req(
        &h.app,
        "GET",
        &format!("/goals/{goal_id}/links"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        glinks["data"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["target_type"] == "task" && l["target_id"] == created_parent_id)
    );
}
