#!/bin/bash
# Deploy 9router to imrnes from the payload CI built.
#
# Runs as root on imrnes, invoked ONLY through /usr/local/bin/gh-actions-9router,
# which is a forced command: the CI key cannot run anything else on this host.
#
# A release is unpacked beside the live one and swapped by symlink, so a failed
# start leaves the previous release serving. node_modules is installed per
# release rather than shared: a shared tree pins one Next version against several
# .next builds, which crashes at boot with "canonicalBase" instead of failing the
# deploy. Secrets and data live outside the release tree and are never touched.
#
# The build happens in CI because imrnes runs other services and has no Rust/Bun
# toolchain worth keeping; a `next build` on the box would compete for the RAM
# that keeps them up.

set -euo pipefail

APP=/opt/9router
RELEASES=$APP/releases
CURRENT=$APP/current
UNIT=9router
SERVICE_USER=9router
DATA_DIR=/var/lib/9router
UPLOAD=$APP/upload/9router-payload.tar.gz
PORT=2028
PUBLIC_HOST=omniroute.imrnes.team
KEEP=3

say() { printf '%s\n' "$*"; }
fatal() { printf 'FATAL: %s\n' "$*" >&2; exit 1; }

# ── pre-flight ─────────────────────────────────────────────────────────────
say "── pre-flight ──"
[ -f "$UPLOAD" ] || fatal "no payload at $UPLOAD"
# A truncated upload is the failure this catches: tar would fail halfway through
# unpacking and leave a half-release that still looks like a directory.
tar -tzf "$UPLOAD" >/dev/null || fatal "payload is not a readable tarball"

SHA=$(tar xzOf "$UPLOAD" ./.deploy-sha 2>/dev/null | tr -d '\r\n' || true)
[ -n "$SHA" ] || fatal "payload has no .deploy-sha marker"
RELEASE=$RELEASES/$SHA

say "payload  : $(du -h "$UPLOAD" | cut -f1) sha=$SHA"
say "release  : $RELEASE"

# ── runtime user and dirs ──────────────────────────────────────────────────
# The unit runs as an unprivileged user, so the account has to exist before the
# first start. Idempotent: a redeploy must not touch an existing account.
ensure_service_user() {
  id -u "$SERVICE_USER" >/dev/null 2>&1 && return 0
  useradd --system --create-home --home-dir "$APP" --shell /usr/sbin/nologin "$SERVICE_USER"
  say "created service user $SERVICE_USER"
}

ensure_service_user
mkdir -p "$RELEASES" "$DATA_DIR" "$APP/upload"
chown -R "$SERVICE_USER:$SERVICE_USER" "$RELEASES" "$DATA_DIR"

# ── unpack ─────────────────────────────────────────────────────────────────
say "── unpack ──"
STAGING=$RELEASES/.staging-$$
rm -rf "$STAGING"
mkdir -p "$STAGING"
tar -xzf "$UPLOAD" -C "$STAGING" --exclude=.deploy-sha

# Assert the binary before the symlink moves: a partial payload would otherwise
# only surface as a failed health check after the cutover.
[ -f "$STAGING/9router" ] || fatal "payload has no 9router binary"
chmod +x "$STAGING/9router"

rm -rf "$RELEASE"
mv "$STAGING" "$RELEASE"
chown -R "$SERVICE_USER:$SERVICE_USER" "$RELEASE"

# ── secrets ────────────────────────────────────────────────────────────────
# .env lives outside the release tree, so it survives every deploy. Generated
# exactly once: regenerating on redeploy would invalidate every stored session
# and every issued API key.
say "── secrets ──"
if [ -f "$APP/.env" ]; then
  say "reusing existing $APP/.env (secrets preserved)"
  grep -q '^SERVER_HOST=' "$APP/.env" || echo "SERVER_HOST=127.0.0.1" >> "$APP/.env"
  grep -q '^APP_ENV=' "$APP/.env" || echo "APP_ENV=production" >> "$APP/.env"
  grep -q '^TRUSTED_HOSTS=' "$APP/.env" || echo "TRUSTED_HOSTS=$PUBLIC_HOST,127.0.0.1,localhost" >> "$APP/.env"
  grep -q '^APP_KEY=' "$APP/.env" || echo "APP_KEY=base64:$(openssl rand -base64 32)" >> "$APP/.env"
  grep -q '^DB_CONNECTION=' "$APP/.env" || echo "DB_CONNECTION=sqlite" >> "$APP/.env"
  grep -q '^DATABASE_URL=' "$APP/.env" || echo "DATABASE_URL=sqlite://$DATA_DIR/9router.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000" >> "$APP/.env"
else
  umask 077
  {
    echo "PORT=$PORT"
    echo "SERVER_HOST=127.0.0.1"
    echo "APP_ENV=production"
    echo "TRUSTED_HOSTS=$PUBLIC_HOST,127.0.0.1,localhost"
    echo "APP_KEY=base64:$(openssl rand -base64 32)"
    echo "DATA_DIR=$DATA_DIR"
    echo "DB_CONNECTION=sqlite"
    echo "DATABASE_URL=sqlite://$DATA_DIR/9router.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000"
    echo "JWT_SECRET=$(openssl rand -hex 32)"
    # Human-readable so the operator can log in; the others are never read by a
    # human. Changed from the dashboard after the first login.
    echo "INITIAL_PASSWORD=$(openssl rand -base64 24 | tr -dc 'A-Za-z0-9' | head -c 16)"
  } > "$APP/.env"
  say "generated $APP/.env with fresh secrets"
  say "  dashboard login password: $(grep '^INITIAL_PASSWORD=' "$APP/.env" | cut -d= -f2)"
fi
chown "$SERVICE_USER:$SERVICE_USER" "$APP/.env"
chmod 600 "$APP/.env"

# ── unit ───────────────────────────────────────────────────────────────────
# Installed from the payload so the running unit always matches the deployed
# commit; a unit left behind from an older layout would keep serving the old
# tree while this script reported success.
say "── unit ──"
UNIT_SRC=$RELEASE/deploy/imrnes/9router.service
if [ -f "$UNIT_SRC" ]; then
  install -m 0644 "$UNIT_SRC" "/etc/systemd/system/$UNIT.service"
  systemctl daemon-reload
  # Enabled, not just started: a host reboot that leaves the gateway down is the
  # same outage as a failed deploy, only later and with nobody watching.
  systemctl enable "$UNIT" >/dev/null 2>&1 || true
else
  say "warning: payload has no unit file; keeping the installed unit"
fi

PREVIOUS=$(readlink -f "$CURRENT" 2>/dev/null || true)
say "previous : ${PREVIOUS:-none}"

# ── activate ───────────────────────────────────────────────────────────────
say "── swap ──"
NEW_LINK=$CURRENT.new.$$
ln -sfn "$RELEASE" "$NEW_LINK"
if [ -L "$CURRENT" ]; then
  mv -Tf "$NEW_LINK" "$CURRENT"   # atomic rename(2)
else
  rm -rf "$CURRENT"
  mv -Tf "$NEW_LINK" "$CURRENT"
fi
[ -x "$CURRENT/9router" ] || fatal "$CURRENT does not point at a release"

# ── migrate ────────────────────────────────────────────────────────────────
say "── migrate ──"
( cd "$CURRENT" && set -a && . "$APP/.env" && set +a && "./9router" migrate --force ) || fatal "migration failed"
if [ -d "$DATA_DIR/db" ] && [ ! -f "$DATA_DIR/.legacy-imported" ]; then
  say "importing legacy Bun data from $DATA_DIR"
  ( cd "$CURRENT" && set -a && . "$APP/.env" && set +a && "./9router" legacy:import "$DATA_DIR" ) || fatal "legacy import failed"
  touch "$DATA_DIR/.legacy-imported"
fi
chown -R "$SERVICE_USER:$SERVICE_USER" "$DATA_DIR"

# ── restart ────────────────────────────────────────────────────────────────
say "── restart ──"
# `systemctl restart` alone can race: the old process may not have released the
# port by the time the new one binds, giving EADDRINUSE. Stop, then wait for the
# port to actually close. Probed with bash's /dev/tcp rather than `fuser`,
# because psmisc is not installed on this host and a deploy must not depend on a
# package a fresh image may not carry.
systemctl stop "$UNIT" 2>/dev/null || true
for attempt in $(seq 1 15); do
  if ! (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then
    break
  fi
  if [ "$attempt" = "15" ]; then
    say "warning: port $PORT still bound after 15s, starting anyway"
  fi
  sleep 1
done
systemctl start "$UNIT"

# ── health ─────────────────────────────────────────────────────────────────
# Both probes must pass. /api/health alone is not enough: it answers 200 from a
# process that cannot open its database, which is exactly what a Node launcher
# against bun:sqlite produced — a green deploy with a broken dashboard.
#
# The chat probe is the third leg, and the one that exercises the Next route
# loader: a corrupt server chunk answers 500 at module load (ChunkLoadError)
# while /api/health keeps reporting 200. A healthy route answers 4xx for a
# bogus key; 500/000 means the route failed to load.
say "── health ──"
healthy=0
for attempt in $(seq 1 40); do
  health=$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 "http://127.0.0.1:$PORT/api/health" 2>/dev/null || echo 000)
  auth=$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 "http://127.0.0.1:$PORT/api/auth/status" 2>/dev/null || echo 000)
  chat=$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 -X POST "http://127.0.0.1:$PORT/api/v1/chat/completions" \
    -H 'Content-Type: application/json' -H 'Authorization: Bearer health-probe-invalid' -d '{}' 2>/dev/null || echo 000)
  case "$chat" in 400|401|403|404|429) chat_ok=1 ;; *) chat_ok=0 ;; esac
  if [ "$health" = "200" ] && [ "$auth" = "200" ] && [ "$chat_ok" = "1" ]; then
    say "attempt $attempt: /api/health $health, /api/auth/status $auth, /api/v1/chat/completions $chat"
    healthy=1
    break
  fi
  [ "$attempt" = "40" ] && say "attempt $attempt: /api/health $health, /api/auth/status $auth, /api/v1/chat/completions $chat"
  sleep 2
done

if [ "$healthy" != "1" ]; then
  say "FAIL: $UNIT did not serve both probes on 127.0.0.1:$PORT"
  journalctl -u "$UNIT" -n 40 --no-pager | tail -40
  # Leaving the host on a release that does not start is worse than leaving it
  # one commit behind.
  if [ -n "$PREVIOUS" ] && [ -d "$PREVIOUS" ]; then
    say "rolling back to $PREVIOUS"
    ln -sfn "$PREVIOUS" "$CURRENT"
    systemctl restart "$UNIT"
    say "rolled back"
  fi
  exit 1
fi

# ── prune ──────────────────────────────────────────────────────────────────
# Runs last: pruning first would destroy the rollback target of the release you
# are rolling back to.
say "── prune ──"
LIVE=$(basename "$(readlink -f "$CURRENT")")
ls -1dt "$RELEASES"/*/ 2>/dev/null | tail -n +$((KEEP + 1)) | while read -r old; do
  name=$(basename "$old")
  [ "$name" = "$LIVE" ] && continue
  say "removing $old"
  rm -rf "$old"
done

rm -f "$UPLOAD"

say "── result ──"
systemctl is-active "$UNIT"
say "deployed $SHA -> $CURRENT"
say "OK"
