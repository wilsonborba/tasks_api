use std::{collections::HashMap, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use sqlx::Row;
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{error::AppError, logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::{
            PostgresHook,
            db::Db,
            schemas::{
                get as get_schema, get_latest_published, publish_next_version, retire, save_draft,
                seed_system_schemas,
            },
        },
        remote::{
            CouchDbHook, FsmHook, RedisHook,
            couchdb::{DocumentStore, MemoryDocumentStore, save_validated_document},
            fsm::{MediaStore, MemoryMediaStore},
            redis_cache::{CacheStore, MemoryCache},
        },
    },
    domain::services::{StoreHooks, guardrail::SchemaField},
    presentation::api::{AppState, router},
};

async fn isolated_sqlite_db() -> Arc<Db> {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    db
}

#[tokio::test]
async fn sqlite_migration_is_idempotent_and_postgres_migration_has_no_jsonb_or_arrays() {
    let pg_sql = include_str!("../migrations/postgres/001_initial_schema.sql");
    let upper = pg_sql.to_ascii_uppercase();
    assert!(
        !upper.contains("JSONB"),
        "PostgreSQL schema must not use JSONB"
    );
    assert!(
        !upper.contains(" ARRAY"),
        "PostgreSQL schema must not use ARRAY columns"
    );
    assert!(
        !pg_sql.contains("[]"),
        "PostgreSQL schema must not use array [] column types"
    );

    let db = isolated_sqlite_db().await;
    // Applying the exact migration a second time must succeed idempotently.
    db.apply_sqlite_test_migrations().await.unwrap();

    let expected_tables = [
        "schema_versions",
        "schema_fields",
        "workspaces",
        "workspace_members",
        "workspace_invites",
        "workspace_agents",
        "projects",
        "list_groups",
        "lists",
        "workflow_flags",
        "tasks",
        "tags",
        "task_tags",
        "task_assignees",
        "task_links",
        "external_resource_links",
        "task_reminders",
        "user_roles",
        "user_role_bindings",
        "goals",
        "goal_links",
        "ai_task_drafts",
        "attachments",
    ];
    for table in expected_tables {
        let row = sqlx::query("SELECT name FROM sqlite_master WHERE type = 'table' AND name = $1")
            .bind(table)
            .fetch_optional(&db.pool)
            .await
            .unwrap();
        assert!(row.is_some(), "expected table {table} to exist");
    }

    // Verify fixed 5-status constraint on tasks rejects invalid statuses.
    sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id) \
         VALUES ('ws-1', 'personal-u1', 'Personal', 'personal', 'tasks', 'u-1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    let bad_status = sqlx::query(
        "INSERT INTO tasks (id, workspace_id, title, owner_app_id, created_via_app_id, actor_type, actor_id, status) \
         VALUES ('t-bad', 'ws-1', 'Bad status', 'tasks', 'tasks', 'human', 'u-1', 'archived')",
    )
    .execute(&db.pool)
    .await;
    assert!(
        bad_status.is_err(),
        "invalid task status must be rejected by CHECK constraint"
    );
}

#[tokio::test]
async fn seed_schemas_and_immutability_and_version_n_plus_1_work() {
    let db = isolated_sqlite_db().await;
    seed_system_schemas(&db).await.unwrap();
    // Idempotent second seed call.
    seed_system_schemas(&db).await.unwrap();

    for name in [
        "task_payload",
        "schedule_spec",
        "goal_payload",
        "ai_draft_payload",
    ] {
        let schema = get_latest_published(&db, "system", name).await.unwrap();
        assert!(schema.is_some(), "seed schema {name} must be published");
    }

    // Mutating a published schema version directly must fail with 409 Conflict.
    let mut published_v1 = get_schema(&db, "system", "task_payload", 1)
        .await
        .unwrap()
        .unwrap();
    published_v1.fields.push(SchemaField {
        path: "extra_field".into(),
        field_type: "string".into(),
        required: false,
        description: None,
    });
    let err = save_draft(&db, &published_v1).await.unwrap_err();
    assert_eq!(err.status(), StatusCode::CONFLICT);
    assert_eq!(err.code(), "schema_immutable");

    // Publishing version N+1 leaves v1 untouched and resolves v2 as latest published.
    let mut v2_fields = get_schema(&db, "system", "task_payload", 1)
        .await
        .unwrap()
        .unwrap()
        .fields;
    v2_fields.push(SchemaField {
        path: "priority_note".into(),
        field_type: "string".into(),
        required: false,
        description: Some("Optional priority note".into()),
    });
    let v2 = publish_next_version(&db, "system", "task_payload", Some("v2".into()), v2_fields)
        .await
        .unwrap();
    assert_eq!(v2.version, 2);
    assert_eq!(v2.status, "published");

    let latest = get_latest_published(&db, "system", "task_payload")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.version, 2);

    // Retiring v1 also preserves immutability against draft overwrites.
    assert!(retire(&db, "system", "task_payload", 1).await.unwrap());
    let retire_edit_err = save_draft(&db, &published_v1).await.unwrap_err();
    assert_eq!(retire_edit_err.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn save_validated_document_rejects_422_before_write_and_cleans_orphan_on_pg_failure() {
    let db = isolated_sqlite_db().await;
    seed_system_schemas(&db).await.unwrap();
    let docs = MemoryDocumentStore::new();

    // 1. Invalid payload (undeclared field + wrong checklist item field type) -> 422 and zero CouchDB writes.
    let invalid_payload = json!({
        "description": "Valid text",
        "checklist": [
            { "id": "c1", "title": "Item 1", "completed": "yes" }
        ],
        "unknown_extra": 99
    });
    let err = save_validated_document(
        &db,
        &docs,
        "system",
        "task_payload",
        "task-doc-invalid",
        "task_payload",
        invalid_payload,
        |_doc| async { Ok(()) },
    )
    .await
    .unwrap_err();
    assert_eq!(err.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.code(), "validation_failed");
    assert_eq!(docs.len(), 0, "invalid payload must never reach CouchDB");

    // 2. Valid payload + failing PG pointer closure -> CouchDB orphan must be deleted.
    let valid_payload = json!({
        "description": "Write and rollback test",
        "checklist": [
            { "id": "c1", "title": "Check orphan cleanup", "completed": false }
        ]
    });
    let pg_err = save_validated_document(
        &db,
        &docs,
        "system",
        "task_payload",
        "task-doc-orphan",
        "task_payload",
        valid_payload.clone(),
        |_doc| async { Err(AppError::Internal("Simulated PG pointer failure".into())) },
    )
    .await
    .unwrap_err();
    assert_eq!(pg_err.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        docs.get_doc("task-doc-orphan").await.unwrap().is_none(),
        "orphan CouchDB document must be deleted when PG write fails"
    );
    assert_eq!(docs.len(), 0);

    // 3. Valid payload + successful PG pointer update -> both CouchDB doc and PG pointer exist.
    sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id) \
         VALUES ('ws-1', 'personal-u1', 'Personal', 'personal', 'tasks', 'u-1')",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    let db_clone = db.clone();
    let stored = save_validated_document(
        &db,
        &docs,
        "system",
        "task_payload",
        "task-doc-ok",
        "task_payload",
        valid_payload,
        move |doc| async move {
            sqlx::query(
                "INSERT INTO tasks (id, workspace_id, title, owner_app_id, created_via_app_id, actor_type, actor_id, couch_doc_id, schema_name, schema_version) \
                 VALUES ('t-1', 'ws-1', 'Saved Task', 'tasks', 'tasks', 'human', 'u-1', $1, $2, $3)",
            )
            .bind(&doc.id)
            .bind(&doc.schema_name)
            .bind(doc.schema_version)
            .execute(&db_clone.pool)
            .await?;
            Ok(())
        },
    )
    .await
    .unwrap();

    assert_eq!(stored.id, "task-doc-ok");
    assert_eq!(docs.len(), 1);
    let row = sqlx::query("SELECT couch_doc_id, schema_name, CAST(schema_version AS INTEGER) AS v FROM tasks WHERE id = 't-1'")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let doc_id: String = row.try_get("couch_doc_id").unwrap();
    let schema_name: String = row.try_get("schema_name").unwrap();
    let schema_version: i64 = row.try_get("v").unwrap();
    assert_eq!(doc_id, "task-doc-ok");
    assert_eq!(schema_name, "task_payload");
    assert_eq!(schema_version, 1);
}

#[tokio::test]
async fn memory_cache_and_fsm_doubles_and_live_ready_probes_work() {
    let cache = Arc::new(MemoryCache::new());
    cache.set("tasks:list:1", "cached-v1", 60).await;
    cache.set("tasks:list:2", "cached-v2", 60).await;
    cache.set("other:key", "keep", 60).await;
    assert_eq!(
        cache.get("tasks:list:1").await.as_deref(),
        Some("cached-v1")
    );
    assert_eq!(cache.invalidate_prefix("tasks:list:").await, 2);
    assert_eq!(cache.get("tasks:list:1").await, None);
    assert_eq!(cache.get("other:key").await.as_deref(), Some("keep"));

    let fsm = Arc::new(MemoryMediaStore::new());
    let uploaded = fsm
        .upload("ws-1", "spec.txt", "text/plain", b"hello tasks".to_vec())
        .await
        .unwrap();
    let (bytes, content_type) = fsm.download(&uploaded.key).await.unwrap().unwrap();
    assert_eq!(bytes, b"hello tasks");
    assert_eq!(content_type, "text/plain");
    assert!(fsm.delete(&uploaded.key).await.unwrap());
    assert!(fsm.download(&uploaded.key).await.unwrap().is_none());

    let db = isolated_sqlite_db().await;
    let docs = Arc::new(MemoryDocumentStore::new());
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let hooks = StoreHooks {
        postgres: Arc::new(PostgresHook::with_db(db)),
        couchdb: Arc::new(CouchDbHook::with_store(docs.clone())),
        redis: Arc::new(RedisHook::with_cache(cache)),
        fsm: Arc::new(FsmHook::with_media(fsm)),
    };
    let settings = Settings::from_map(&HashMap::new());
    let state = Arc::new(AppState::with_hooks(settings, logs_tx, hooks));

    let ok_resp = router(state.clone())
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);

    docs.set_fail_puts(true);
    let fail_resp = router(state)
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fail_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value =
        serde_json::from_slice(&to_bytes(fail_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(body["message"]["code"], "service_not_ready");
    assert_eq!(body["data"]["checks"]["couchdb"]["ready"], false);
}
