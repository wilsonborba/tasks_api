-- Phase 5 Planning Pro tables (SQLite test mirror).
-- Zero JSONB and zero array columns.

CREATE TABLE IF NOT EXISTS cycles (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    description TEXT,
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'planned',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT cycles_state_check CHECK (state IN ('planned', 'active', 'completed'))
);

CREATE INDEX IF NOT EXISTS idx_cycles_workspace
    ON cycles(workspace_id, project_id, state);

CREATE TABLE IF NOT EXISTS cycle_tasks (
    cycle_id TEXT NOT NULL REFERENCES cycles(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (cycle_id, task_id)
);

CREATE INDEX IF NOT EXISTS idx_cycle_tasks_task
    ON cycle_tasks(task_id);

CREATE TABLE IF NOT EXISTS milestones (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    description TEXT,
    target_date TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT milestones_state_check CHECK (state IN ('open', 'completed', 'archived'))
);

CREATE INDEX IF NOT EXISTS idx_milestones_workspace
    ON milestones(workspace_id, project_id, state);

CREATE TABLE IF NOT EXISTS milestone_tasks (
    milestone_id TEXT NOT NULL REFERENCES milestones(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (milestone_id, task_id)
);

CREATE INDEX IF NOT EXISTS idx_milestone_tasks_task
    ON milestone_tasks(task_id);

CREATE TABLE IF NOT EXISTS saved_views (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    view_type TEXT NOT NULL,
    couch_doc_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    created_by_actor_type TEXT NOT NULL,
    created_by_actor_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT saved_views_type_check CHECK (view_type IN ('list', 'board', 'calendar', 'timeline')),
    CONSTRAINT saved_views_actor_type_check CHECK (created_by_actor_type IN ('human', 'agent', 'app'))
);

CREATE INDEX IF NOT EXISTS idx_saved_views_workspace
    ON saved_views(workspace_id, project_id, view_type);

CREATE TABLE IF NOT EXISTS workspace_webhooks (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    signing_secret TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT 1,
    created_by_user_uuid_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_workspace_webhooks_workspace
    ON workspace_webhooks(workspace_id, is_active);

CREATE TABLE IF NOT EXISTS workspace_webhook_events (
    webhook_id TEXT NOT NULL REFERENCES workspace_webhooks(id) ON DELETE CASCADE,
    event_type TEXT NOT NULL,
    PRIMARY KEY (webhook_id, event_type)
);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY,
    webhook_id TEXT NOT NULL REFERENCES workspace_webhooks(id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    event_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    attempt_count INTEGER NOT NULL,
    status TEXT NOT NULL,
    response_status INTEGER,
    error_message TEXT,
    delivered_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT webhook_deliveries_status_check CHECK (status IN ('delivered', 'failed')),
    CONSTRAINT webhook_deliveries_attempts_check CHECK (attempt_count > 0)
);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_webhook
    ON webhook_deliveries(webhook_id, delivered_at DESC);
