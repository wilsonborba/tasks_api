-- Phase 4 collaboration tables and external resource link labels (PostgreSQL).
-- Zero JSONB and zero array columns.

ALTER TABLE external_resource_links
    ADD COLUMN IF NOT EXISTS label TEXT;

CREATE TABLE IF NOT EXISTS comments (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    couch_doc_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    schema_version BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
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
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT activity_log_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app'))
);

CREATE INDEX IF NOT EXISTS idx_activity_log_workspace
    ON activity_log(workspace_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_activity_log_task
    ON activity_log(task_id, created_at DESC);
