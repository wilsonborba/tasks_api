-- Migration 004: Application release artifacts for public proxied downloads and FSM binary management.
-- Normalized relational table with zero JSONB and zero array columns.

CREATE TABLE IF NOT EXISTS app_releases (
    release_id TEXT PRIMARY KEY CHECK (release_id <> ''),
    platform TEXT NOT NULL CHECK (platform IN ('android', 'linux-x64', 'macos', 'ios')),
    version TEXT NOT NULL CHECK (version <> ''),
    fsm_key TEXT NOT NULL CHECK (fsm_key <> ''),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size_bytes BIGINT NOT NULL CHECK (size_bytes > 0),
    filename TEXT NOT NULL CHECK (filename <> ''),
    is_active BIGINT NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
    version_code BIGINT,
    release_notes TEXT,
    channel TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (platform, version)
);

CREATE UNIQUE INDEX IF NOT EXISTS app_releases_single_active_idx
    ON app_releases (platform)
    WHERE is_active = 1;
