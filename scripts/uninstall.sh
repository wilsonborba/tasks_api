#!/usr/bin/env bash
# Stop, disable, and remove the system systemd unit /etc/systemd/system/tasks-api.service.
set -euo pipefail

UNIT_NAME="tasks-api.service"
UNIT_PATH="/etc/systemd/system/$UNIT_NAME"

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Run this uninstaller with sudo (it removes $UNIT_PATH)." >&2
  exit 1
fi
command -v systemctl >/dev/null || { echo "systemctl is required." >&2; exit 1; }

if systemctl list-unit-files "$UNIT_NAME" --no-legend | grep -q "$UNIT_NAME"; then
  systemctl stop "$UNIT_NAME" || true
  systemctl disable "$UNIT_NAME" || true
fi

if [[ -f "$UNIT_PATH" ]]; then
  rm -f "$UNIT_PATH"
fi

systemctl daemon-reload
echo "Removed $UNIT_PATH."
