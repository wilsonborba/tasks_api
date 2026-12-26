#!/usr/bin/env bash
# Apply the Tasks API storage structure (PostgreSQL DDL + CouchDB database and indexes).
# The server binary and scripts/install.sh never run DDL migrations automatically.
#
#   scripts/migrate.sh --dry-run   show the sanitized target and steps, change nothing
#   scripts/migrate.sh --yes       apply PostgreSQL migrations and CouchDB setup
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENV_FILE="${TASKS_ENV_FILE:-$ROOT_DIR/.env}"
MODE="${1:-}"

if [[ "$MODE" != "--yes" && "$MODE" != "--dry-run" ]]; then
  echo "Usage: $0 --dry-run | --yes" >&2
  exit 2
fi

PREVIEW_SOURCE=""
if [[ -f "$ENV_FILE" ]]; then
  set -a
  # shellcheck disable=SC1090
  source "$ENV_FILE"
  set +a
  PREVIEW_SOURCE="$ENV_FILE"
elif [[ "$MODE" == "--dry-run" && -f "$ROOT_DIR/.env.example" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$ROOT_DIR/.env.example"
  set +a
  PREVIEW_SOURCE="$ROOT_DIR/.env.example (dry-run preview)"
elif [[ -z "${DATABASE_URL:-}" || -z "${COUCHDB_URL:-}" ]]; then
  echo "Missing $ENV_FILE (copy .env.example to .env and set target credentials)." >&2
  exit 1
else
  PREVIEW_SOURCE="process environment"
fi

: "${DATABASE_URL:?DATABASE_URL is required}"
: "${COUCHDB_URL:?COUCHDB_URL is required}"
COUCHDB_DATABASE="${COUCHDB_DATABASE:-tasks_docs}"
DATABASE_URL="${DATABASE_URL//\\\//\/}"
COUCHDB_URL="${COUCHDB_URL//\\\//\/}"

# Print target without password credentials.
PG_TARGET="$(printf '%s' "$DATABASE_URL" | sed -E 's#://([^:/@]+):[^@]*@#://\1:***@#')"
mapfile -t MIGRATIONS < <(find "$ROOT_DIR/migrations/postgres" -maxdepth 1 -name '*.sql' | sort)

if [[ "${#MIGRATIONS[@]}" -eq 0 ]]; then
  echo "No PostgreSQL migrations found in $ROOT_DIR/migrations/postgres." >&2
  exit 1
fi

echo "Environment source: $PREVIEW_SOURCE"
echo "PostgreSQL target:  $PG_TARGET"
echo "CouchDB target:     ${COUCHDB_URL%/}/$COUCHDB_DATABASE"
for m in "${MIGRATIONS[@]}"; do
  echo "  migration: $(basename "$m")"
done

if [[ "$MODE" == "--dry-run" ]]; then
  echo "Dry run: nothing changed."
  exit 0
fi

command -v psql >/dev/null || { echo "psql is required." >&2; exit 1; }
command -v curl >/dev/null || { echo "curl is required." >&2; exit 1; }

if [[ "$DATABASE_URL" == *":change_me@"* || "${COUCHDB_PASSWORD:-}" == "change_me" ]]; then
  echo "Refusing to run --yes with placeholder change_me credentials." >&2
  exit 1
fi

for m in "${MIGRATIONS[@]}"; do
  echo "Applying $(basename "$m")..."
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 --single-transaction -f "$m"
done

COUCH_AUTH=()
if [[ -n "${COUCHDB_USER:-}" && -n "${COUCHDB_PASSWORD:-}" ]]; then
  COUCH_AUTH=(-u "$COUCHDB_USER:$COUCHDB_PASSWORD")
fi
couch() { curl -sS -o /dev/null -w '%{http_code}' "${COUCH_AUTH[@]}" "$@"; }

code="$(couch -X PUT "${COUCHDB_URL%/}/$COUCHDB_DATABASE")"
case "$code" in
  201|202) echo "CouchDB database $COUCHDB_DATABASE created." ;;
  412) echo "CouchDB database $COUCHDB_DATABASE already exists." ;;
  *) echo "CouchDB database creation failed (HTTP $code)." >&2; exit 1 ;;
esac

create_index() {
  local name="$1" fields="$2"
  local status
  status="$(couch -X POST -H 'Content-Type: application/json' "${COUCHDB_URL%/}/$COUCHDB_DATABASE/_index" \
    -d "{\"index\":{\"fields\":$fields},\"name\":\"$name\",\"ddoc\":\"tasks\",\"type\":\"json\"}")"
  if [[ "$status" != "200" ]]; then
    echo "CouchDB index $name failed (HTTP $status)." >&2
    exit 1
  fi
  echo "CouchDB index $name ready."
}

create_index docs-by-scope-schema '["type","scope_id","schema_name"]'

echo "Migration finished. Start or restart tasks-api now."
