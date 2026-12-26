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

## API Documentation

Public API documentation for registered Asodya services lives centrally in `api_for_apps` at `/docs` (`/apps/tasks/v1/...`).

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](./LICENSE) and [NOTICE](./NOTICE).
