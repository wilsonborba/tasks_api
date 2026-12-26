#!/usr/bin/env bash
# Build and install the Tasks API as a system systemd service (/etc/systemd/system/tasks-api.service).
# Never installs under systemctl --user and never runs database migrations.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVICE_USER="${TASKS_SERVICE_USER:-${SUDO_USER:-$(stat -c '%U' "$ROOT_DIR")}}"
SERVICE_GROUP="$(id -gn "$SERVICE_USER")"
UNIT_NAME="tasks-api.service"
UNIT_PATH="/etc/systemd/system/$UNIT_NAME"
CARGO_TARGET="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
BIN_PATH="$CARGO_TARGET/release/tasks_api"

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Run this installer with sudo (it installs $UNIT_PATH)." >&2
  exit 1
fi
if [[ ! -f "$ROOT_DIR/.env" ]]; then
  echo "Create $ROOT_DIR/.env first (see .env.example)." >&2
  exit 1
fi
command -v cargo >/dev/null || { echo "cargo is required." >&2; exit 1; }
command -v systemctl >/dev/null || { echo "systemctl is required." >&2; exit 1; }

echo "Building tasks_api release binary..."
sudo -u "$SERVICE_USER" env CARGO_TARGET_DIR="$CARGO_TARGET" \
  cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --release

sed \
  -e "s#@ROOT_DIR@#$ROOT_DIR#g" \
  -e "s#@SERVICE_USER@#$SERVICE_USER#g" \
  -e "s#@SERVICE_GROUP@#$SERVICE_GROUP#g" \
  -e "s#@BIN_PATH@#$BIN_PATH#g" \
  "$ROOT_DIR/scripts/tasks-api.service" > "$UNIT_PATH"
chmod 0644 "$UNIT_PATH"

systemctl daemon-reload
systemctl enable "$UNIT_NAME"
systemctl restart "$UNIT_NAME"
sleep 2
systemctl --no-pager --full status "$UNIT_NAME" || {
  echo "tasks-api failed to start. Check: journalctl -u $UNIT_NAME -n 50" >&2
  echo "Apply pending schema migrations with: scripts/migrate.sh --yes" >&2
  exit 1
}

echo "Installed and started $UNIT_PATH. No migration was run."
