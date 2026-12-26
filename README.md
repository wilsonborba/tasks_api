# Asodya Tasks API (`tasks_api`)

Rust backend service for Asodya Tasks. It replaces the legacy Python Plane Slim service and provides a fast, progressive task and project management API that scales from simple personal to-do lists to structured workspaces, goals, roles, and multi-agent collaboration.

## Architecture

The service follows a layered DDD layout under `src/`:

- `src/core/`: configuration, structured single-line logging, error mapping, and standard JSON response envelopes.
- `src/dal/`: `local/` (PostgreSQL and SQLite test adapters), `remote/` (CouchDB, Redis, and FSM adapters), and `data/` (seed schema definitions).
- `src/domain/`: `models/`, `services/`, and `tasks/` (background dispatchers).
- `src/presentation/`: `api/` (Axum routes, handlers, and DTOs) and optional `cli/`.

### Data Storage

- **PostgreSQL**: operational records, workspaces, permissions, invites, fixed statuses, schedules (`next_due_at`), reminders, personal focus roles, goals, and the versioned payload schema registry (`schema_versions` and `schema_fields`).
- **CouchDB**: schema-validated flexible payloads (descriptions, schedule rules, custom fields, comments, saved views, and AI task drafts).
- **Redis**: bounded read cache for thin list projections and published schemas.
- **FSM**: binary file attachments under a dedicated app namespace.

## Configuration

Copy `.env.example` to `.env` and set the required values. Secrets belong only in `.env`.

## Plane Slim Migration, Cutover, and Rollback Runbook

Use `tasks-migrate` (or `scripts/migrate_plane_slim.sh`) to export a read-only backup from legacy Plane Slim and import records idempotently into `tasks_api`. Never commit snapshots or production DSNs into git, and never run write steps against production without a verified backup and `--yes`.

### 1. Pre-Cutover Checklist

1. Confirm PostgreSQL, CouchDB, Redis (`DB /2`), and FSM (`tasks` namespace) are reachable and empty/ready.
2. Run SQL schema migrations explicitly with `scripts/migrate.sh --dry-run`, then `scripts/migrate.sh --yes` after owner approval.
3. Verify `tasks_api` passes `/health` and `/ready` on its staging port (`8115`).
4. Export a read-only Plane Slim backup snapshot without modifying legacy tables:
   ```bash
   ./scripts/migrate_plane_slim.sh export \
     --plane-db "postgres://<USER>:<PASS>@<LEGACY_PLANE_HOST>:5432/<PLANE_DB>" \
     --annotations-db "postgres://<USER>:<PASS>@<ANNOTATIONS_HOST>:5432/<ANNOTATIONS_DB>" \
     --out "/var/backups/tasks/plane_slim_snapshot.json"
   ```
5. Preview status mappings and checksum verification with dry-run mode:
   ```bash
   ./scripts/migrate_plane_slim.sh import \
     --snapshot "/var/backups/tasks/plane_slim_snapshot.json" \
     --dry-run
   ```

### 2. Maintenance Cutover Steps

1. Put the legacy Plane Slim service in maintenance/read-only state so no new writes land during the final snapshot window.
2. Re-run `export` to capture the final snapshot and verify the SHA-256 `source_checksum`.
3. Execute the idempotent import with explicit `--yes` and save the verification report:
   ```bash
   ./scripts/migrate_plane_slim.sh import \
     --snapshot "/var/backups/tasks/plane_slim_snapshot.json" \
     --yes \
     --report "/var/backups/tasks/plane_migration_report.json"
   ```
4. Re-run the `import` command once or verify counts in `plane_migration_report.json`: confirm `tasks_skipped_existing` matches exported non-archived work-items and `tasks_created == 0` on rerun.
5. Update `PORT=8011` in `.env`, activate the system service (`/etc/systemd/system/tasks-api.service`), and verify `/apps/tasks/v1/health`, `/apps/tasks/v1/ready`, and `/apps/tasks/v1/version`.
6. Deploy the updated `annotations_api` release targeting `tasks_api`. Keep the stopped legacy `plane-slim` container/service intact during the post-cutover verification window before archiving.

### 3. Rollback Procedure

If a regression occurs before the verification window closes:

1. Stop `tasks-api.service` and restore gateway routing to the previous upstream port.
2. Restart the untouched legacy `plane-slim` unit and restore the previous `annotations_api` release (with `owner_plane_containers` intact).
3. Inspect `/logs/stream` or `journalctl -u tasks-api -n 200` and fix forward before scheduling the next cutover attempt.

## API Documentation

Public API documentation for registered Asodya services lives centrally in `api_for_apps` at `/docs` (`/apps/tasks/v1/...`).

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](./LICENSE) and [NOTICE](./NOTICE).
