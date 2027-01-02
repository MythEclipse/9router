#!/usr/bin/env bash
# 9Router — native launcher.
#
# Installed to /opt/9router/bin/9router by the deploy job, so it is versioned
# with the code it starts rather than edited by hand on the host. The binary is
# self-contained; only the runtime data directory needs to exist.
set -euo pipefail

APP_DIR="${APP_DIR:-/opt/9router/current}"
BIN="$APP_DIR/9router"
HOST="${SERVER_HOST:-127.0.0.1}"
PORT="${PORT:-4014}"
export APP_URL="${APP_URL:-https://9router.asepharyana.my.id}"
export DB_CONNECTION=sqlite
export DATABASE_URL="sqlite:///var/lib/9router/9router.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000"
if [ -f /var/lib/9router/.app_key ] && [ -z "${APP_KEY:-}" ]; then
  APP_KEY="$(cat /var/lib/9router/.app_key)"
  export APP_KEY
fi

if [ ! -x "$BIN" ]; then
  echo "9router launcher: binary not found at $BIN" >&2
  exit 1
fi

cd "$APP_DIR"
if [ "$#" -eq 0 ] || [ "${1#-}" != "$1" ]; then
  exec "$BIN" serve --host "$HOST" --port "$PORT" "$@"
fi
exec "$BIN" "$@"
