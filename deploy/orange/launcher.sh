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

if [ ! -x "$BIN" ]; then
  echo "9router launcher: binary not found at $BIN" >&2
  exit 1
fi

cd "$APP_DIR"
exec "$BIN" --host "$HOST" --port "$PORT" "$@"
