-- Phase 4 collaboration tables (SQLite test mirror).
-- `external_resource_links.label` is ensured idempotently in `Db::apply_sqlite_test_migrations`.

CREATE TABLE IF NOT EXISTS comments (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    couch_doc_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT comments_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app'))
);

CREATE INDEX IF NOT EXISTS idx_comments_task
    ON comments(task_id, created_at);

CREATE TABLE IF NOT EXISTS activity_log (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    event_type TEXT NOT NULL,
    summary TEXT NOT NULL,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT activity_log_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app'))
);

CREATE INDEX IF NOT EXISTS idx_activity_log_workspace
    ON activity_log(workspace_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_activity_log_task
    ON activity_log(task_id, created_at DESC);
