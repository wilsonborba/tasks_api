-- Migration 001 (SQLite test dialect): Tasks v2 core operational tables and versioned schema registry.
-- Idempotent: safe to re-run on an already migrated SQLite database.

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS schema_versions (
    scope_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    version INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    description TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    published_at TEXT,
    PRIMARY KEY (scope_id, schema_name, version),
    CONSTRAINT schema_versions_status_check CHECK (status IN ('draft', 'published', 'retired')),
    CONSTRAINT schema_versions_version_check CHECK (version > 0)
);

CREATE TABLE IF NOT EXISTS schema_fields (
    scope_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    version INTEGER NOT NULL,
    field_path TEXT NOT NULL,
    field_type TEXT NOT NULL,
    is_required INTEGER NOT NULL DEFAULT 0,
    description TEXT,
    PRIMARY KEY (scope_id, schema_name, version, field_path),
    CONSTRAINT schema_fields_type_check CHECK (
        field_type IN ('string', 'integer', 'float', 'boolean', 'date', 'datetime', 'object', 'array')
    ),
    CONSTRAINT schema_fields_required_check CHECK (is_required IN (0, 1)),
    FOREIGN KEY (scope_id, schema_name, version)
        REFERENCES schema_versions(scope_id, schema_name, version) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_schema_versions_status
    ON schema_versions(scope_id, schema_name, status);

CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    owner_app_id TEXT NOT NULL,
    owner_user_uuid_id TEXT,
    allow_tasks_app_writes INTEGER NOT NULL DEFAULT 1,
    allow_public_task_sharing INTEGER NOT NULL DEFAULT 1,
    visibility TEXT NOT NULL DEFAULT 'private',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT workspaces_kind_check CHECK (kind IN ('personal', 'app', 'team')),
    CONSTRAINT workspaces_visibility_check CHECK (visibility IN ('private', 'public'))
);

CREATE INDEX IF NOT EXISTS idx_workspaces_owner_app
    ON workspaces(owner_app_id, kind);

CREATE INDEX IF NOT EXISTS idx_workspaces_owner_user
    ON workspaces(owner_user_uuid_id);

CREATE TABLE IF NOT EXISTS workspace_members (
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_uuid_id TEXT NOT NULL,
    member_role TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (workspace_id, user_uuid_id),
    CONSTRAINT workspace_members_role_check CHECK (member_role IN ('owner', 'admin', 'member', 'viewer'))
);

CREATE TABLE IF NOT EXISTS workspace_invites (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    target_member_role TEXT NOT NULL,
    created_by_user_uuid_id TEXT NOT NULL,
    max_uses INTEGER,
    use_count INTEGER NOT NULL DEFAULT 0,
    expires_at TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT workspace_invites_role_check CHECK (target_member_role IN ('admin', 'member', 'viewer')),
    CONSTRAINT workspace_invites_uses_check CHECK (use_count >= 0 AND (max_uses IS NULL OR max_uses > 0))
);

CREATE TABLE IF NOT EXISTS workspace_agents (
    agent_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    owner_user_uuid_id TEXT NOT NULL,
    member_role TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT workspace_agents_role_check CHECK (member_role IN ('owner', 'admin', 'member', 'viewer'))
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    key_prefix TEXT,
    name TEXT NOT NULL,
    visibility TEXT NOT NULL DEFAULT 'private',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT projects_visibility_check CHECK (visibility IN ('private', 'public'))
);

CREATE INDEX IF NOT EXISTS idx_projects_workspace
    ON projects(workspace_id, position);

CREATE TABLE IF NOT EXISTS list_groups (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE TABLE IF NOT EXISTS lists (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    list_group_id TEXT REFERENCES list_groups(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    visibility TEXT NOT NULL DEFAULT 'private',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT lists_visibility_check CHECK (visibility IN ('private', 'public'))
);

CREATE INDEX IF NOT EXISTS idx_lists_workspace
    ON lists(workspace_id, project_id, position);

CREATE TABLE IF NOT EXISTS workflow_flags (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    bound_status TEXT,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    UNIQUE (workspace_id, name),
    CONSTRAINT workflow_flags_bound_status_check CHECK (
        bound_status IS NULL OR bound_status IN ('idea', 'todo', 'in_progress', 'completed', 'cancelled')
    )
);

CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    list_id TEXT REFERENCES lists(id) ON DELETE SET NULL,
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    task_key TEXT,
    title TEXT NOT NULL,
    owner_app_id TEXT NOT NULL,
    created_via_app_id TEXT NOT NULL,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    task_kind TEXT NOT NULL DEFAULT 'todo',
    status TEXT NOT NULL DEFAULT 'todo',
    workflow_flag_id TEXT REFERENCES workflow_flags(id) ON DELETE SET NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    is_important INTEGER NOT NULL DEFAULT 0,
    my_day_date TEXT,
    horizon TEXT,
    horizon_key TEXT,
    start_date TEXT,
    due_date TEXT,
    next_due_at TEXT,
    position INTEGER NOT NULL DEFAULT 0,
    visibility TEXT NOT NULL DEFAULT 'private',
    public_share_id TEXT UNIQUE,
    public_include_description INTEGER NOT NULL DEFAULT 0,
    public_include_subtasks INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    couch_doc_id TEXT,
    schema_name TEXT,
    schema_version INTEGER,
    completed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT tasks_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app')),
    CONSTRAINT tasks_kind_check CHECK (task_kind IN ('todo', 'work_item')),
    CONSTRAINT tasks_status_check CHECK (status IN ('idea', 'todo', 'in_progress', 'completed', 'cancelled')),
    CONSTRAINT tasks_horizon_check CHECK (
        horizon IS NULL OR horizon IN ('day', 'week', 'month', 'quarter', 'semester', 'year')
    ),
    CONSTRAINT tasks_visibility_check CHECK (visibility IN ('private', 'public')),
    CONSTRAINT tasks_revision_check CHECK (revision > 0)
);

CREATE INDEX IF NOT EXISTS idx_tasks_workspace_status
    ON tasks(workspace_id, status, position);

CREATE INDEX IF NOT EXISTS idx_tasks_next_due_at
    ON tasks(next_due_at);

CREATE INDEX IF NOT EXISTS idx_tasks_parent
    ON tasks(parent_task_id);

CREATE TABLE IF NOT EXISTS tags (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    UNIQUE (workspace_id, name)
);

CREATE TABLE IF NOT EXISTS task_tags (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, tag_id)
);

CREATE TABLE IF NOT EXISTS task_assignees (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    assigned_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (task_id, actor_type, actor_id),
    CONSTRAINT task_assignees_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app'))
);

CREATE TABLE IF NOT EXISTS task_links (
    source_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    target_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    link_type TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (source_task_id, target_task_id, link_type),
    CONSTRAINT task_links_type_check CHECK (link_type IN ('blocks', 'blocked_by', 'relates_to', 'duplicates'))
);

CREATE TABLE IF NOT EXISTS external_resource_links (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    source_app TEXT NOT NULL,
    resource_type TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    UNIQUE (task_id, source_app, resource_type, resource_id)
);

CREATE TABLE IF NOT EXISTS task_reminders (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    remind_at TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'notification',
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT task_reminders_kind_check CHECK (kind IN ('notification', 'alarm')),
    CONSTRAINT task_reminders_status_check CHECK (status IN ('pending', 'fired', 'snoozed', 'dismissed'))
);

CREATE INDEX IF NOT EXISTS idx_task_reminders_due
    ON task_reminders(status, remind_at);

CREATE TABLE IF NOT EXISTS user_roles (
    id TEXT PRIMARY KEY,
    user_uuid_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    UNIQUE (user_uuid_id, name)
);

CREATE TABLE IF NOT EXISTS user_role_bindings (
    user_uuid_id TEXT NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    user_role_id TEXT NOT NULL REFERENCES user_roles(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (user_uuid_id, target_type, target_id),
    CONSTRAINT user_role_bindings_target_check CHECK (target_type IN ('workspace', 'project', 'list', 'task'))
);

CREATE TABLE IF NOT EXISTS goals (
    id TEXT PRIMARY KEY,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    owner_user_uuid_id TEXT NOT NULL,
    parent_goal_id TEXT REFERENCES goals(id) ON DELETE CASCADE,
    user_role_id TEXT REFERENCES user_roles(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    horizon TEXT,
    horizon_key TEXT,
    target_value REAL,
    current_value REAL,
    unit TEXT,
    visibility TEXT NOT NULL DEFAULT 'private',
    couch_doc_id TEXT,
    schema_name TEXT,
    schema_version INTEGER,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT goals_horizon_check CHECK (
        horizon IS NULL OR horizon IN ('day', 'week', 'month', 'quarter', 'semester', 'year')
    ),
    CONSTRAINT goals_visibility_check CHECK (visibility IN ('private', 'public'))
);

CREATE TABLE IF NOT EXISTS goal_links (
    goal_id TEXT NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    PRIMARY KEY (goal_id, target_type, target_id),
    CONSTRAINT goal_links_target_check CHECK (target_type IN ('project', 'list', 'task'))
);

CREATE TABLE IF NOT EXISTS ai_task_drafts (
    id TEXT PRIMARY KEY,
    owner_app_id TEXT NOT NULL,
    user_uuid_id TEXT NOT NULL,
    source_note_id TEXT,
    status TEXT NOT NULL DEFAULT 'pending_review',
    couch_doc_id TEXT NOT NULL,
    schema_name TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT ai_task_drafts_status_check CHECK (status IN ('pending_review', 'applied', 'discarded', 'expired'))
);

CREATE INDEX IF NOT EXISTS idx_ai_task_drafts_status_expires
    ON ai_task_drafts(status, expires_at);

CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    fsm_key TEXT NOT NULL,
    filename TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    on_behalf_of_user_uuid_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
    CONSTRAINT attachments_size_check CHECK (size_bytes >= 0),
    CONSTRAINT attachments_actor_type_check CHECK (actor_type IN ('human', 'agent', 'app'))
);
