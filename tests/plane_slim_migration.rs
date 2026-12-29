use std::{collections::HashMap, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::Value;
use sqlx::Row;
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::{db::Db, plane_export::export_read_only_snapshot},
        remote::{
            couchdb::{DocumentStore, MemoryDocumentStore},
            fsm::MemoryMediaStore,
            redis_cache::MemoryCache,
        },
    },
    domain::services::plane_migration::import_plane_snapshot,
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";
const ANN_KEY: &str = "ann-test-key";

async fn build_legacy_dbs() -> (Db, Db) {
    let plane_db = Db::connect("sqlite::memory:").unwrap();
    sqlx::raw_sql(
        r#"
        CREATE TABLE projects (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            identifier TEXT NOT NULL,
            description TEXT,
            deleted_at TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE states (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            "group" TEXT NOT NULL,
            sequence REAL NOT NULL,
            deleted_at TEXT
        );
        CREATE TABLE issues (
            id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            parent_id TEXT,
            state_id TEXT,
            name TEXT NOT NULL,
            description_stripped TEXT,
            description_html TEXT,
            priority TEXT NOT NULL,
            start_date TEXT,
            target_date TEXT,
            sequence_id INTEGER NOT NULL,
            completed_at TEXT,
            archived_at TEXT,
            is_draft BOOLEAN NOT NULL DEFAULT FALSE,
            deleted_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        INSERT INTO projects (id, name, identifier, description, created_at) VALUES
            ('proj-a', 'User A Notes Tasks', 'ANN001', 'Private tasks for user A', '2026-12-01T00:00:00Z'),
            ('proj-b', 'User B Notes Tasks', 'ANN002', 'Private tasks for user B', '2026-12-01T00:01:00Z');
        INSERT INTO states (id, project_id, name, "group", sequence) VALUES
            ('st-a-backlog', 'proj-a', 'Backlog', 'backlog', 10000),
            ('st-a-open', 'proj-a', 'Todo', 'unstarted', 20000),
            ('st-a-wip', 'proj-a', 'QA Review', 'started', 30000),
            ('st-a-done', 'proj-a', 'Done', 'completed', 40000),
            ('st-a-cancel', 'proj-a', 'Cancelled', 'cancelled', 50000),
            ('st-b-open', 'proj-b', 'Todo', 'unstarted', 20000);
        INSERT INTO issues (
            id, project_id, parent_id, state_id, name, description_stripped, description_html,
            priority, start_date, target_date, sequence_id, completed_at, is_draft, created_at, updated_at
        ) VALUES
            ('iss-1', 'proj-a', NULL, 'st-a-backlog', 'Explore API cutover', 'Rough idea notes', '', 'low', NULL, '2027-01-10', 1, NULL, FALSE, '2026-12-02T10:00:00Z', '2026-12-02T10:00:00Z'),
            ('iss-2', 'proj-a', NULL, 'st-a-open', 'Prepare launch runbook', NULL, '<p>Review <b>checklist</b></p>', 'urgent', '2027-01-01', '2027-01-15', 2, NULL, FALSE, '2026-12-02T10:01:00Z', '2026-12-02T10:01:00Z'),
            ('iss-3', 'proj-a', 'iss-2', 'st-a-wip', 'Verify rollback steps', 'Child task under launch runbook', '', 'high', NULL, '2027-01-12', 3, NULL, FALSE, '2026-12-02T10:02:00Z', '2026-12-02T10:02:00Z'),
            ('iss-4', 'proj-a', NULL, 'st-a-done', 'Archive legacy secrets', 'Completed cleanup', '', 'medium', NULL, NULL, 4, '2026-12-03T12:00:00Z', FALSE, '2026-12-02T10:03:00Z', '2026-12-03T12:00:00Z'),
            ('iss-5', 'proj-a', NULL, 'st-a-cancel', 'Deprecated flag test', NULL, NULL, 'none', NULL, NULL, 5, NULL, FALSE, '2026-12-02T10:04:00Z', '2026-12-02T10:04:00Z'),
            ('iss-6', 'proj-b', NULL, 'st-b-open', 'User B confidential note task', 'Should stay hidden from User A', '', 'medium', NULL, '2027-02-01', 1, NULL, FALSE, '2026-12-02T11:00:00Z', '2026-12-02T11:00:00Z'),
            ('iss-draft-skip', 'proj-a', NULL, 'st-a-open', 'Skip draft issue', NULL, NULL, 'none', NULL, NULL, 6, NULL, TRUE, '2026-12-02T11:05:00Z', '2026-12-02T11:05:00Z');
        "#,
    )
    .execute(&plane_db.pool)
    .await
    .unwrap();

    let ann_db = Db::connect("sqlite::memory:").unwrap();
    sqlx::raw_sql(
        r#"
        CREATE TABLE owner_plane_containers (
            owner_id TEXT PRIMARY KEY,
            plane_project_id TEXT NOT NULL,
            plane_identifier TEXT NOT NULL,
            open_state_id TEXT NOT NULL,
            in_progress_state_id TEXT,
            completed_state_id TEXT NOT NULL,
            cancelled_state_id TEXT,
            created_at INTEGER NOT NULL
        );
        INSERT INTO owner_plane_containers VALUES
            ('11111111-1111-4111-8111-111111111111', 'proj-a', 'ANN001', 'st-a-open', 'st-a-wip', 'st-a-done', 'st-a-cancel', 1),
            ('22222222-2222-4222-8222-222222222222', 'proj-b', 'ANN002', 'st-b-open', NULL, 'st-b-done', NULL, 1);
        "#,
    )
    .execute(&ann_db.pool)
    .await
    .unwrap();

    (plane_db, ann_db)
}

#[tokio::test]
async fn read_only_export_import_and_idempotent_rerun_preserve_all_records() {
    let (plane_db, ann_db) = build_legacy_dbs().await;

    // 1. Export read-only snapshot from legacy fixtures.
    let snapshot = export_read_only_snapshot(&plane_db, Some(&ann_db))
        .await
        .unwrap();
    assert_eq!(snapshot.containers.len(), 2);
    assert_eq!(snapshot.projects.len(), 2);
    assert_eq!(snapshot.states.len(), 6);
    assert_eq!(snapshot.issues.len(), 6);

    // Confirm legacy database row counts were untouched.
    let legacy_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM issues")
        .fetch_one(&plane_db.pool)
        .await
        .unwrap();
    assert_eq!(legacy_count, 7);

    // 2. Setup fresh target Tasks v2 SQLite + CouchDB stores.
    let tasks_db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    tasks_db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(MemoryCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    // 3. Dry-run import verifies mapping without writing any target rows.
    let dry_report = import_plane_snapshot(&tasks_db, docs.as_ref(), &snapshot, true)
        .await
        .unwrap();
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.imported_counts.tasks_created, 0);
    assert_eq!(dry_report.status_breakdown["idea"], 1);
    assert_eq!(dry_report.status_breakdown["todo"], 2);
    assert_eq!(dry_report.status_breakdown["in_progress"], 1);
    assert_eq!(dry_report.status_breakdown["completed"], 1);
    assert_eq!(dry_report.status_breakdown["cancelled"], 1);

    let pre_tasks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks")
        .fetch_one(&tasks_db.pool)
        .await
        .unwrap();
    assert_eq!(pre_tasks, 0);

    // 4. Live import transfers all 6 issues cleanly under owner_app_id="annotations".
    let report_1 = import_plane_snapshot(&tasks_db, docs.as_ref(), &snapshot, false)
        .await
        .unwrap();
    assert!(!report_1.dry_run);
    assert_eq!(report_1.exported_counts.issues, 6);
    assert_eq!(report_1.imported_counts.workspaces_ensured, 2);
    assert_eq!(report_1.imported_counts.lists_ensured, 2);
    assert_eq!(report_1.imported_counts.tasks_created, 6);
    assert_eq!(report_1.imported_counts.tasks_skipped_existing, 0);
    assert_eq!(report_1.imported_counts.descriptions_stored, 5);
    assert_eq!(report_1.status_breakdown["idea"], 1);
    assert_eq!(report_1.status_breakdown["todo"], 2);
    assert_eq!(report_1.status_breakdown["in_progress"], 1);
    assert_eq!(report_1.status_breakdown["completed"], 1);
    assert_eq!(report_1.status_breakdown["cancelled"], 1);

    // Verify fields, HTML-stripped description, due dates, and parent subtask link.
    let iss2_row = sqlx::query(
        "SELECT t.id, t.title, t.status, t.priority, t.due_date, t.couch_doc_id, t.owner_app_id \
         FROM tasks t JOIN external_resource_links erl ON erl.task_id = t.id \
         WHERE erl.source_app = 'plane_slim' AND erl.resource_id = 'iss-2'",
    )
    .fetch_one(&tasks_db.pool)
    .await
    .unwrap();
    assert_eq!(
        iss2_row.try_get::<String, _>("title").unwrap(),
        "Prepare launch runbook"
    );
    assert_eq!(iss2_row.try_get::<String, _>("status").unwrap(), "todo");
    assert_eq!(iss2_row.try_get::<i32, _>("priority").unwrap(), 4);
    assert_eq!(
        iss2_row.try_get::<String, _>("due_date").unwrap(),
        "2027-01-15"
    );
    assert_eq!(
        iss2_row.try_get::<String, _>("owner_app_id").unwrap(),
        "annotations"
    );
    let doc_id: String = iss2_row.try_get("couch_doc_id").unwrap();
    let doc = docs.get_doc(&doc_id).await.unwrap().unwrap();
    assert_eq!(doc.payload["description"], "Review checklist");

    let iss3_row = sqlx::query(
        "SELECT t.parent_task_id, t.status FROM tasks t \
         JOIN external_resource_links erl ON erl.task_id = t.id \
         WHERE erl.source_app = 'plane_slim' AND erl.resource_id = 'iss-3'",
    )
    .fetch_one(&tasks_db.pool)
    .await
    .unwrap();
    assert_eq!(
        iss3_row.try_get::<String, _>("parent_task_id").unwrap(),
        iss2_row.try_get::<String, _>("id").unwrap()
    );
    assert_eq!(
        iss3_row.try_get::<String, _>("status").unwrap(),
        "in_progress"
    );

    // 5. Idempotent re-import skips all existing items and creates zero duplicate rows.
    let report_2 = import_plane_snapshot(&tasks_db, docs.as_ref(), &snapshot, false)
        .await
        .unwrap();
    assert_eq!(report_2.imported_counts.tasks_created, 0);
    assert_eq!(report_2.imported_counts.tasks_skipped_existing, 6);
    assert_eq!(report_2.imported_counts.workspaces_ensured, 0);
    assert_eq!(report_2.imported_counts.lists_ensured, 0);

    let total_tasks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks")
        .fetch_one(&tasks_db.pool)
        .await
        .unwrap();
    assert_eq!(total_tasks, 6);

    // 6. Verify Tasks HTTP API enforces per-owner isolation across migrated workspaces while allowing `annotations` backend access.
    let settings = Settings::from_map(&HashMap::from([(
        "SERVICE_APP_KEYS".into(),
        format!(r#"{{"annotations":"{ANN_KEY}"}}"#),
    )]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        tasks_db.clone(),
        docs,
        cache,
        media,
    ));
    let app = router(state);

    let resp_a = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/tasks")
                .header("x-uuid", USER_A)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_a.status(), StatusCode::OK);
    let json_a: Value =
        serde_json::from_slice(&to_bytes(resp_a.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(json_a["data"]["items"].as_array().unwrap().len(), 5);

    let resp_b = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/tasks")
                .header("x-uuid", USER_B)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_b.status(), StatusCode::OK);
    let json_b: Value =
        serde_json::from_slice(&to_bytes(resp_b.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    let b_items = json_b["data"]["items"].as_array().unwrap();
    assert_eq!(b_items.len(), 1);
    assert_eq!(b_items[0]["title"], "User B confidential note task");

    let resp_ann = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/tasks")
                .header(header::AUTHORIZATION, format!("Bearer {ANN_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ann.status(), StatusCode::OK);
    let json_ann: Value =
        serde_json::from_slice(&to_bytes(resp_ann.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(json_ann["data"]["items"].as_array().unwrap().len(), 6);
}

#[tokio::test]
async fn migration_normalizes_unhyphenated_owner_uuids_canonically() {
    let (plane_db, ann_db) = build_legacy_dbs().await;
    let unhyphenated_owner = "88888888888848888888888888888888";
    let canonical_owner = "88888888-8888-4888-8888-888888888888";

    sqlx::query(
        "INSERT INTO owner_plane_containers VALUES \
         ($1, 'proj-unhyphen', 'ANN003', 'st-u-open', NULL, 'st-u-done', NULL, 1)",
    )
    .bind(unhyphenated_owner.to_uppercase())
    .execute(&ann_db.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO projects (id, name, identifier, description, created_at) \
         VALUES ('proj-unhyphen', 'Unhyphenated Owner Project', 'ANN003', NULL, '2026-12-01T00:02:00Z')",
    )
    .execute(&plane_db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO states (id, project_id, name, \"group\", sequence) \
         VALUES ('st-u-open', 'proj-unhyphen', 'Todo', 'unstarted', 20000)",
    )
    .execute(&plane_db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO issues (id, project_id, parent_id, state_id, name, description_stripped, \
         description_html, priority, start_date, target_date, sequence_id, completed_at, is_draft, created_at, updated_at) \
         VALUES ('iss-u-1', 'proj-unhyphen', NULL, 'st-u-open', 'Normalized owner task', NULL, NULL, 'medium', NULL, NULL, 1, NULL, FALSE, '2026-12-02T12:00:00Z', '2026-12-02T12:00:00Z')",
    )
    .execute(&plane_db.pool)
    .await
    .unwrap();

    let snapshot = export_read_only_snapshot(&plane_db, Some(&ann_db)).await.unwrap();
    let tasks_db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    tasks_db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());

    import_plane_snapshot(&tasks_db, docs.as_ref(), &snapshot, false)
        .await
        .unwrap();

    let stored_owner: String = sqlx::query_scalar(
        "SELECT owner_user_uuid_id FROM workspaces WHERE slug = $1",
    )
    .bind(format!("annotations-{canonical_owner}"))
    .fetch_one(&tasks_db.pool)
    .await
    .unwrap();
    assert_eq!(stored_owner, canonical_owner);

    let member_uuid: String = sqlx::query_scalar(
        "SELECT wm.user_uuid_id FROM workspace_members wm \
         JOIN workspaces w ON w.id = wm.workspace_id \
         WHERE w.slug = $1",
    )
    .bind(format!("annotations-{canonical_owner}"))
    .fetch_one(&tasks_db.pool)
    .await
    .unwrap();
    assert_eq!(member_uuid, canonical_owner);

    let settings = Settings::from_map(&HashMap::from([(
        "DATABASE_URL".into(),
        "sqlite::memory:".into(),
    )]));
    let logs_tx: broadcast::Sender<String> = broadcast::channel(STREAM_BUFFER_CAPACITY).0;
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        tasks_db,
        docs,
        Arc::new(MemoryCache::new()),
        Arc::new(MemoryMediaStore::new()),
    ));
    let app = router(state);

    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/tasks")
                .header("x-uuid", canonical_owner)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json_val: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    let items = json_val["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "Normalized owner task");
}
