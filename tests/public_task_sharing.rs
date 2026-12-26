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
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::db::Db,
        remote::{
            couchdb::MemoryDocumentStore,
            fsm::{MediaStore, MemoryMediaStore},
            redis_cache::{CacheFuture, CacheStore, MemoryCache},
        },
    },
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";

const ALLOWED_ROOT_KEYS: &[&str] = &[
    "public_share_id",
    "title",
    "status",
    "updated_at",
    "due_date",
    "priority",
    "workflow_flag_name",
    "tags",
    "description",
    "subtasks",
];

const ALLOWED_SUBTASK_KEYS: &[&str] = &["title", "status", "is_completed"];

const BLOCKLIST_KEYS: &[&str] = &[
    "id",
    "task_id",
    "workspace_id",
    "project_id",
    "list_id",
    "parent_task_id",
    "user_uuid_id",
    "owner_user_uuid_id",
    "owner_app_id",
    "created_via_app_id",
    "actor_type",
    "actor_id",
    "on_behalf_of_user_uuid_id",
    "email",
    "assignees",
    "members",
    "invites",
    "agents",
    "comments",
    "activity_log",
    "reminder_at",
    "reminders",
    "user_roles",
    "goals",
    "drafts",
    "custom_fields",
    "attachments",
    "external_resource_links",
    "couch_doc_id",
    "schema_name",
    "schema_version",
    "revision",
];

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
    cache: Arc<SpyCache>,
    media: Arc<MemoryMediaStore>,
}

async fn setup() -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(SpyCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::from([(
        "SERVICE_APP_KEYS".into(),
        r#"{"annotations":"ann-test-key"}"#.into(),
    )]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        db.clone(),
        docs,
        cache.clone(),
        media.clone(),
    ));

    Harness {
        app: router(state),
        db,
        cache,
        media,
    }
}

async fn json_req(
    app: &Router,
    method: &str,
    path: &str,
    user: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(u) = user {
        builder = builder.header("x-uuid", u);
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
    let cache_control = resp
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    (status, json, cache_control)
}

fn collect_all_object_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                keys.insert(k.clone());
                collect_all_object_keys(v, keys);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_all_object_keys(item, keys);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn public_task_sharing_enforces_workspace_gate_confirmation_revoke_and_strict_allowlist() {
    let h = setup().await;

    // 1. Create a Team workspace with public sharing disabled initially.
    let (st, ws_json, _) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        Some(USER_A),
        Some(json!({
            "name": "Controlled Team",
            "kind": "team",
            "allow_public_task_sharing": false,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_id = ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Add USER_B as a viewer (must NOT be allowed to toggle task visibility).
    let (st, _, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/members"),
        Some(USER_A),
        Some(json!({ "user_uuid_id": USER_B, "member_role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 2. Create a task (must default to visibility = "private").
    let (st, task_json, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        Some(json!({
            "title": "Launch Checklist",
            "status": "in_progress",
            "priority": 2,
            "due_date": "2027-01-15",
            "description": "<script>alert('xss')</script>Safe **summary** note",
            "checklist": [{ "id": "c1", "title": "Private item", "completed": false }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_id = task_json["data"]["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(task_json["data"]["task"]["visibility"], "private");

    // Anonymous lookup using internal task_id or random string returns 404.
    let (st, _, _) = json_req(
        &h.app,
        "GET",
        &format!("/public/tasks/{task_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 3. Populate every private/linked table on `task_id` to prove zero leakage onto the public payload.
    // Workflow flag + tags.
    sqlx::query("INSERT INTO workflow_flags (id, workspace_id, name, bound_status) VALUES ('wf-1', $1, 'QA Ready', 'in_progress')")
        .bind(&ws_id)
        .execute(&h.db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET workflow_flag_id = 'wf-1' WHERE id = $1")
        .bind(&task_id)
        .execute(&h.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tags (id, workspace_id, name) VALUES ('tag-1', $1, 'release'), ('tag-2', $1, 'backend')")
        .bind(&ws_id)
        .execute(&h.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) VALUES ($1, 'tag-1'), ($1, 'tag-2')")
        .bind(&task_id)
        .execute(&h.db.pool)
        .await
        .unwrap();

    // Assignees, reminders, external links, AI drafts, roles, goals, and FSM attachment.
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/assignees"),
        Some(USER_A),
        Some(json!({ "actor_type": "human", "actor_id": USER_A })),
    )
    .await;
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{task_id}/reminders"),
        Some(USER_A),
        Some(json!({ "remind_at": "2027-01-14T09:00:00Z", "kind": "alarm" })),
    )
    .await;
    sqlx::query("INSERT INTO external_resource_links (id, task_id, source_app, resource_type, resource_id) VALUES ('ext-1', $1, 'annotations', 'note', 'secret-note-99')")
        .bind(&task_id)
        .execute(&h.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ai_task_drafts (id, owner_app_id, user_uuid_id, source_note_id, status, couch_doc_id, schema_name, schema_version, expires_at) VALUES ('draft-1', 'annotations', $1, 'secret-note-99', 'applied', 'draft-doc-1', 'ai_draft_payload', 1, '2027-01-20T00:00:00Z')")
        .bind(USER_A)
        .execute(&h.db.pool)
        .await
        .unwrap();
    let (_, role_json, _) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        Some(json!({ "name": "Private Role" })),
    )
    .await;
    let role_id = role_json["data"]["role"]["id"].as_str().unwrap().to_owned();
    let _ = json_req(
        &h.app,
        "PUT",
        "/roles/bindings",
        Some(USER_A),
        Some(json!({ "target_type": "task", "target_id": task_id, "user_role_id": role_id })),
    )
    .await;
    let (_, goal_json, _) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        Some(json!({ "title": "Private Vision Goal" })),
    )
    .await;
    let goal_id = goal_json["data"]["goal"]["id"].as_str().unwrap().to_owned();
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/goals/{goal_id}/links"),
        Some(USER_A),
        Some(json!({ "target_type": "task", "target_id": task_id })),
    )
    .await;
    let uploaded = h
        .media
        .upload(
            "tasks",
            "secret-spec.pdf",
            "application/pdf",
            b"secret pdf bytes".to_vec(),
        )
        .await
        .unwrap();
    sqlx::query("INSERT INTO attachments (id, workspace_id, task_id, fsm_key, filename, content_type, size_bytes, actor_type, actor_id) VALUES ('att-1', $1, $2, $3, 'secret-spec.pdf', 'application/pdf', 16, 'human', $4)")
        .bind(&ws_id)
        .bind(&task_id)
        .bind(&uploaded.key)
        .bind(USER_A)
        .execute(&h.db.pool)
        .await
        .unwrap();

    // Child and grandchild subtasks.
    let (st, sub1, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        Some(json!({ "title": "Public Subtask 1", "parent_task_id": task_id, "status": "completed" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sub1_id = sub1["data"]["task"]["id"].as_str().unwrap().to_owned();
    let (st, _, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        Some(json!({ "title": "Nested Subtask 2", "parent_task_id": sub1_id, "status": "todo" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 4. Workspace gate blocks publishing with HTTP 403 `public_sharing_disabled`.
    let (st, err_json, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}/visibility"),
        Some(USER_A),
        Some(json!({ "visibility": "public", "confirm_public": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err_json["message"]["code"], "public_sharing_disabled");

    // Enable `allow_public_task_sharing` on workspace.
    let (st, _, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/workspaces/{ws_id}"),
        Some(USER_A),
        Some(json!({ "allow_public_task_sharing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Viewer USER_B still cannot change task visibility (403).
    let (st, _, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}/visibility"),
        Some(USER_B),
        Some(json!({ "visibility": "public", "confirm_public": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Missing `confirm_public: true` rejected with 422 `public_confirmation_required`.
    let (st, err_json, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}/visibility"),
        Some(USER_A),
        Some(json!({ "visibility": "public", "confirm_public": false })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err_json["message"]["code"], "public_confirmation_required");

    // 5. Public preview defaults `include_description=false` and `include_subtasks=false`.
    let (st, preview_default, _) = json_req(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/public-preview"),
        Some(USER_A),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        preview_default["data"]["public_task"]
            .get("description")
            .is_none()
    );
    assert!(
        preview_default["data"]["public_task"]
            .get("subtasks")
            .is_none()
    );
    assert_ne!(
        preview_default["data"]["public_task"]["public_share_id"],
        task_id
    );

    // 6. Publish explicitly with both opt-in booleans = true; verify cache invalidation.
    let before_inv = h.cache.invalidations.load(Ordering::SeqCst);
    let (st, pub_res, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}/visibility"),
        Some(USER_A),
        Some(json!({
            "visibility": "public",
            "confirm_public": true,
            "public_include_description": true,
            "public_include_subtasks": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(h.cache.invalidations.load(Ordering::SeqCst) > before_inv);

    let share_id = pub_res["data"]["public_share_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(share_id, task_id);

    // Preview after publishing matches the anonymous GET response identically.
    let (st, preview_after, _) = json_req(
        &h.app,
        "GET",
        &format!("/tasks/{task_id}/public-preview"),
        Some(USER_A),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Anonymous GET /public/tasks/{public_share_id} (no auth headers).
    let (st, public_json, cache_ctrl) = json_req(
        &h.app,
        "GET",
        &format!("/public/tasks/{share_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cache_ctrl.as_deref(), Some("no-store"));
    assert_eq!(preview_after["data"], public_json["data"]);

    let card = &public_json["data"]["public_task"];
    assert_eq!(card["public_share_id"], share_id);
    assert_eq!(card["title"], "Launch Checklist");
    assert_eq!(card["status"], "in_progress");
    assert_eq!(card["due_date"], "2027-01-15");
    assert_eq!(card["priority"], 2);
    assert_eq!(card["workflow_flag_name"], "QA Ready");
    assert_eq!(card["tags"], json!(["backend", "release"]));
    assert_eq!(card["description"], "Safe **summary** note");
    assert_eq!(
        card["subtasks"],
        json!([
            { "title": "Public Subtask 1", "status": "completed", "is_completed": true },
            { "title": "Nested Subtask 2", "status": "todo", "is_completed": false }
        ])
    );

    // Strict allowlist + hard blocklist assertions across the entire public JSON tree.
    let root_obj = card.as_object().unwrap();
    for key in root_obj.keys() {
        assert!(
            ALLOWED_ROOT_KEYS.contains(&key.as_str()),
            "Unexpected root key in public task JSON: {key}"
        );
    }
    for sub in card["subtasks"].as_array().unwrap() {
        for key in sub.as_object().unwrap().keys() {
            assert!(
                ALLOWED_SUBTASK_KEYS.contains(&key.as_str()),
                "Unexpected subtask key in public task JSON: {key}"
            );
        }
    }
    let mut all_keys = BTreeSet::new();
    collect_all_object_keys(card, &mut all_keys);
    for forbidden in BLOCKLIST_KEYS {
        assert!(
            !all_keys.contains(*forbidden),
            "Blocklisted key appeared in public task JSON: {forbidden}"
        );
    }
    let serialized = card.to_string();
    assert!(!serialized.contains(&task_id));
    assert!(!serialized.contains(&ws_id));
    assert!(!serialized.contains(USER_A));
    assert!(!serialized.contains("secret-spec.pdf"));
    assert!(!serialized.contains("Private item"));
    assert!(!serialized.contains("alert('xss')"));

    // 8. Disabling `allow_public_task_sharing` on workspace immediately blocks public fetch with 404.
    let (st, _, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/workspaces/{ws_id}"),
        Some(USER_A),
        Some(json!({ "allow_public_task_sharing": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = json_req(
        &h.app,
        "GET",
        &format!("/public/tasks/{share_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Re-enable workspace sharing -> public share works again until revoked on task.
    let (st, _, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/workspaces/{ws_id}"),
        Some(USER_A),
        Some(json!({ "allow_public_task_sharing": true })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = json_req(
        &h.app,
        "GET",
        &format!("/public/tasks/{share_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 9. Instant revocation back to `private` immediately returns 404 on old share link.
    let (st, rev_json, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/tasks/{task_id}/visibility"),
        Some(USER_A),
        Some(json!({ "visibility": "private" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rev_json["data"]["visibility"], "private");
    assert_eq!(rev_json["data"]["public_share_id"], Value::Null);

    let (st, _, _) = json_req(
        &h.app,
        "GET",
        &format!("/public/tasks/{share_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}
