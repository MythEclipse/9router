# syntax=docker/dockerfile:1
ARG APP_VERSION=unknown

# --- Stage 1: Build frontend assets ---
FROM node:24-slim AS frontend
WORKDIR /app

RUN npm install -g pnpm@12

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml .npmrc ./
RUN --mount=type=cache,id=pnpm,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile

COPY vite.halogen.config.ts tsconfig.json ./
COPY resources ./resources
COPY public ./public
RUN pnpm run build

# --- Stage 2: Build Rust binary ---
FROM rust:1-slim-bookworm AS builder
WORKDIR /app

RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential cmake pkg-config libsqlite3-dev \
    && rm -rf /var/lib/apt/lists/*

ENV CARGO_INCREMENTAL=0

COPY Cargo.toml Cargo.lock build.rs ./
COPY .cargo ./.cargo
COPY database ./database
COPY src ./src
COPY CHANGELOG.md ./

RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target,target=/app/target \
    cargo build --release --bin 9router \
    && cp /app/target/release/9router /app/9router \
    && strip /app/9router

# --- Stage 3: Minimal runtime image ---
FROM debian:bookworm-slim AS runtime
ARG APP_VERSION
LABEL org.opencontainers.image.title="9router" \
      org.opencontainers.image.version="${APP_VERSION}"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && groupadd --system 9router \
    && useradd --system --gid 9router --create-home --home-dir /app --shell /usr/sbin/nologin 9router \
    && mkdir -p /var/lib/9router \
    && chown -R 9router:9router /var/lib/9router \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY --from=builder --chmod=0755 /app/9router /usr/local/bin/9router
COPY --from=builder /app/CHANGELOG.md /app/CHANGELOG.md
COPY --from=frontend /app/public /app/public
COPY database/migrations /app/database/migrations

ENV PORT=20128 \
    SERVER_HOST=0.0.0.0 \
    DATA_DIR=/var/lib/9router \
    DB_CONNECTION=sqlite \
    DATABASE_URL="sqlite:///var/lib/9router/9router.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000" \
    REQUIRE_LOGIN=true

USER 9router
EXPOSE 20128
VOLUME ["/var/lib/9router"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/20128 && printf 'GET /up HTTP/1.0\\r\\nHost: localhost\\r\\n\\r\\n' >&3 && grep -q '200' <&3"]

ENTRYPOINT ["/bin/sh", "-c"]
CMD ["9router migrate --force && exec 9router serve --host \"${SERVER_HOST}\" --port \"${PORT}\""]
