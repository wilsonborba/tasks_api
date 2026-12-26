#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ $# -eq 0 || "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  cat <<'EOF'
Usage: scripts/migrate_plane_slim.sh <subcommand> [args...]

Wrapper around the tasks-migrate CLI (read-only Plane Slim export and idempotent Tasks import):
  scripts/migrate_plane_slim.sh export --plane-db <URL> [--annotations-db <URL>] --out <SNAPSHOT_JSON>
  scripts/migrate_plane_slim.sh import --snapshot <SNAPSHOT_JSON> [--dry-run] [--yes] [--report <REPORT_JSON>]
  scripts/migrate_plane_slim.sh migrate --plane-db <URL> [--annotations-db <URL>] --snapshot-out <SNAPSHOT_JSON> [--dry-run] [--yes] [--report <REPORT_JSON>]

Notice: Non-dry-run imports always require --yes. Never run without a verified backup snapshot.
EOF
  exit 0
fi

cd "${REPO_ROOT}"
exec cargo run --bin tasks-migrate -- "$@"
