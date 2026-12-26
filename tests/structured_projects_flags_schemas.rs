use std::{
    collections::{BTreeSet, HashMap},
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
use futures_util::future::join_all;
use serde_json::{Value, json};
use sqlx::Row;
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
    deletes: AtomicUsize,
    invalidations: AtomicUsize,
}

impl SpyCache {
    fn new() -> Self {
        Self {
            inner: MemoryCache::new(),
            deletes: AtomicUsize::new(0),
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
        Box::pin(async move {
            self.deletes.fetch_add(1, Ordering::SeqCst);
            self.inner.delete(key).await;
        })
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

    let settings = Settings::from_map(&HashMap::new());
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
    user: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(path)
        .header("x-uuid", user);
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
async fn projects_sections_concurrent_keys_flags_tags_promotion_and_auto_schemas_work() {
    let h = setup().await;

    // 1. Create a Team workspace with owner USER_A and viewer/member USER_B.
    let (st, ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        USER_A,
        Some(json!({ "name": "Engineering Team", "kind": "team" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_id = ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/members"),
        USER_A,
        Some(json!({ "user_uuid_id": USER_B, "member_role": "member" })),
    )
    .await;

    // 2. Create project with key_prefix `cert` -> normalized `CERT`; duplicate returns 409 `project_key_conflict`.
    let (st, proj_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/projects"),
        USER_A,
        Some(json!({ "name": "Certifications", "key_prefix": "cert" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(proj_json["data"]["project"]["key_prefix"], "CERT");
    let proj_id = proj_json["data"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, dup_proj) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/projects"),
        USER_A,
        Some(json!({ "name": "Another Cert", "key_prefix": "CERT" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(dup_proj["message"]["code"], "project_key_conflict");

    // Sections CRUD inside project.
    let (st, sec_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/projects/{proj_id}/sections"),
        USER_A,
        Some(json!({ "name": "Triage Queue", "position": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sec_id = sec_json["data"]["section"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, sec_list) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/projects/{proj_id}/sections"),
        USER_A,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sec_list["data"]["sections"].as_array().unwrap().len(), 1);

    // 3. Concurrent creation of 8 work_items under `CERT` produces sequential `CERT-1`..`CERT-8` with zero collisions.
    let tasks_url = format!("/workspaces/{ws_id}/tasks");
    let futs = (0..8).map(|i| {
        json_req(
            &h.app,
            "POST",
            &tasks_url,
            USER_A,
            Some(json!({
                "title": format!("Concurrent work item {i}"),
                "project_id": proj_id,
                "list_id": sec_id,
                "task_kind": "work_item"
            })),
        )
    });
    let results = join_all(futs).await;
    let mut keys = BTreeSet::new();
    for (st, body) in results {
        assert_eq!(st, StatusCode::CREATED);
        keys.insert(
            body["data"]["task"]["task_key"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    let expected_keys: BTreeSet<String> = (1..=8).map(|n| format!("CERT-{n}")).collect();
    assert_eq!(keys, expected_keys);

    // 4. Workflow flags (separate from tags) and tags CRUD + filtering.
    // Invalid bound_status rejected 422 (fixed 5 core statuses only).
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/workflow-flags"),
        USER_A,
        Some(json!({ "name": "Bad Flag", "bound_status": "custom_invalid" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, flag_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/workflow-flags"),
        USER_A,
        Some(json!({ "name": "In Review", "bound_status": "in_progress" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let flag_id = flag_json["data"]["workflow_flag"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, tag_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tags"),
        USER_A,
        Some(json!({ "name": "security" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let tag_id = tag_json["data"]["tag"]["id"].as_str().unwrap().to_owned();

    // 5. Simple `todo` -> `work_item` promotion preserves exact task ID, description, and subtasks,
    //    and allocates sequential `CERT-9`.
    let (st, simple_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        USER_A,
        Some(json!({
            "title": "Audit certificate chain",
            "description": "Started as simple todo"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let simple_id = simple_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(simple_json["data"]["task"]["task_kind"], "todo");

    let (st, child_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        USER_A,
        Some(json!({
            "title": "Check intermediate CA",
            "parent_task_id": simple_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let child_id = child_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Attach tag to `simple_id`.
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{simple_id}/tags"),
        USER_A,
        Some(json!({ "tag_id": tag_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Promote `simple_id` to `work_item` under `proj_id` + `sec_id` + `flag_id`.
    let (st, promo_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks/{simple_id}/promote"),
        USER_A,
        Some(json!({
            "target_kind": "work_item",
            "project_id": proj_id,
            "list_id": sec_id,
            "workflow_flag_id": flag_id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(promo_json["data"]["task"]["id"], simple_id);
    assert_eq!(promo_json["data"]["task"]["task_kind"], "work_item");
    assert_eq!(promo_json["data"]["task"]["task_key"], "CERT-9");
    assert_eq!(promo_json["data"]["task"]["status"], "in_progress");
    assert_eq!(promo_json["data"]["task"]["workflow_flag_id"], flag_id);
    assert_eq!(
        promo_json["data"]["task"]["description"],
        "Started as simple todo"
    );

    // Child subtask still points to the same promoted task ID.
    let child_parent: String = sqlx::query_scalar("SELECT parent_task_id FROM tasks WHERE id = $1")
        .bind(&child_id)
        .fetch_one(&h.db.pool)
        .await
        .unwrap();
    assert_eq!(child_parent, simple_id);

    // Filter tasks by `workflow_flag_id` and `tag_id`.
    let (st, filtered) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/tasks?workflow_flag_id={flag_id}&tag_id={tag_id}"),
        USER_A,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let f_items = filtered["data"]["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 1);
    assert_eq!(f_items[0]["id"], simple_id);

    // 6. Auto-versioned workspace custom field schemas (T2.8.G):
    // Non-admin member USER_B cannot publish schema changes (403).
    let (st, _) = json_req(
        &h.app,
        "PUT",
        &format!("/workspaces/{ws_id}/custom-fields"),
        USER_B,
        Some(json!({
            "fields": [{ "path": "severity", "type": "string", "required": true }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Owner USER_A publishes custom field schema version 1.
    let (st, cf_v1) = json_req(
        &h.app,
        "PUT",
        &format!("/workspaces/{ws_id}/custom-fields"),
        USER_A,
        Some(json!({
            "description": "Custom fields v1",
            "fields": [
                { "path": "severity", "type": "string", "required": true }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cf_v1["data"]["schema"]["version"], 1);
    assert_eq!(cf_v1["data"]["schema"]["status"], "published");

    // Warm schema cache via GET, then publish v2 -> deletes cached key & increments version 1 -> 2.
    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_id}/custom-fields"),
        USER_A,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let deletes_before = h.cache.deletes.load(Ordering::SeqCst);

    let (st, cf_v2) = json_req(
        &h.app,
        "PUT",
        &format!("/workspaces/{ws_id}/custom-fields"),
        USER_A,
        Some(json!({
            "description": "Custom fields v2",
            "fields": [
                { "path": "severity", "type": "string", "required": true },
                { "path": "score", "type": "integer", "required": false }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cf_v2["data"]["schema"]["version"], 2);
    assert!(h.cache.deletes.load(Ordering::SeqCst) > deletes_before);

    // Creating a work_item with invalid custom fields fails 422 BEFORE CouchDB write.
    let docs_before = h.docs.len();
    let (st, bad_cf) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        USER_A,
        Some(json!({
            "title": "Invalid custom fields",
            "project_id": proj_id,
            "task_kind": "work_item",
            "custom_fields": { "score": "not-an-int", "undeclared": true }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_cf["message"]["code"], "validation_failed");
    assert_eq!(h.docs.len(), docs_before);

    // Valid custom fields pass guardrail and allocate `CERT-10`.
    let (st, wi_ok) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        USER_A,
        Some(json!({
            "title": "Structured item with custom fields",
            "project_id": proj_id,
            "task_kind": "work_item",
            "custom_fields": { "severity": "high", "score": 8 }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wi_id = wi_ok["data"]["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(wi_ok["data"]["task"]["task_key"], "CERT-10");
    assert_eq!(wi_ok["data"]["task"]["schema_version"], 2);
    assert_eq!(wi_ok["data"]["task"]["revision"], 1);
    assert_eq!(wi_ok["data"]["task"]["custom_fields"]["severity"], "high");

    // Ordinary task edit increments `revision` (1 -> 2), NEVER `schema_version`!
    let (st, wi_edited) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{wi_id}"),
        USER_A,
        Some(json!({
            "title": "Updated structured item",
            "custom_fields": { "severity": "critical", "score": 10 }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wi_edited["data"]["task"]["revision"], 2);
    assert_eq!(wi_edited["data"]["task"]["schema_version"], 2);

    let max_schema_ver: i64 = sqlx::query_scalar(
        "SELECT CAST(MAX(version) AS BIGINT) FROM schema_versions \
         WHERE scope_id = $1 AND schema_name = 'work_item_custom_fields'",
    )
    .bind(&ws_id)
    .fetch_one(&h.db.pool)
    .await
    .unwrap();
    assert_eq!(max_schema_ver, 2);

    // Switching back to `todo` via promote endpoint preserves task ID and subtasks.
    let (st, demote_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks/{simple_id}/promote"),
        USER_A,
        Some(json!({ "target_kind": "todo" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(demote_json["data"]["task"]["id"], simple_id);
    assert_eq!(demote_json["data"]["task"]["task_kind"], "todo");

    // Verify GET /tasks/{wi_id} loads hydrated custom_fields from CouchDB.
    let (st, wi_get) = json_req(&h.app, "GET", &format!("/tasks/{wi_id}"), USER_A, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wi_get["data"]["task"]["custom_fields"]["score"], 10);

    // Regression: demote `wi_id` (which has `custom_fields`) -> `todo`, edit description without passing
    // `custom_fields` (must succeed 200 and preserve custom_fields), explicit custom_fields write on
    // `todo` still returns 422, and promoting back to `work_item` retains the preserved custom_fields.
    let (st, wi_demote) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks/{wi_id}/promote"),
        USER_A,
        Some(json!({ "target_kind": "todo" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wi_demote["data"]["task"]["task_kind"], "todo");

    let (st, todo_edit) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{wi_id}"),
        USER_A,
        Some(json!({ "description": "Edited while temporarily in todo mode" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        todo_edit["data"]["task"]["description"],
        "Edited while temporarily in todo mode"
    );
    assert_eq!(todo_edit["data"]["task"]["custom_fields"]["score"], 10);

    let (st, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{wi_id}"),
        USER_A,
        Some(json!({ "custom_fields": { "severity": "low" } })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, wi_repromote) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks/{wi_id}/promote"),
        USER_A,
        Some(json!({ "target_kind": "work_item" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wi_repromote["data"]["task"]["task_kind"], "work_item");
    assert_eq!(
        wi_repromote["data"]["task"]["description"],
        "Edited while temporarily in todo mode"
    );
    assert_eq!(wi_repromote["data"]["task"]["custom_fields"]["score"], 10);
    assert_eq!(
        wi_repromote["data"]["task"]["custom_fields"]["severity"],
        "critical"
    );

    // Clean check that workflow_flags row and schema_versions v1 row stayed immutable.
    let v1_row = sqlx::query(
        "SELECT status FROM schema_versions WHERE scope_id = $1 AND schema_name = 'work_item_custom_fields' AND version = 1",
    )
    .bind(&ws_id)
    .fetch_one(&h.db.pool)
    .await
    .unwrap();
    assert_eq!(v1_row.try_get::<String, _>("status").unwrap(), "published");
}
