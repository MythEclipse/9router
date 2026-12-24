# syntax=docker/dockerfile:1
ARG APP_VERSION=unknown

FROM node:24-bookworm AS assets
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

FROM rust:1-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
# Warm dependency compilation with a stub main so source changes do not rebuild crates.
RUN mkdir -p src && printf 'fn main() {}\n' > src/main.rs && touch src/lib.rs && cargo build --release && rm -rf src
COPY . .
COPY --from=assets /app/public/build /app/public/build
RUN cargo build --release

FROM debian:bookworm-slim AS runner
ARG APP_VERSION
LABEL org.opencontainers.image.title="9router" \
      org.opencontainers.image.version="${APP_VERSION}"
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && useradd --system --create-home --home-dir /app --shell /usr/sbin/nologin 9router \
    && mkdir -p /var/lib/9router \
    && chown -R 9router:9router /var/lib/9router \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /app/target/release/9router /usr/local/bin/9router
COPY --from=builder /app/CHANGELOG.md /app/CHANGELOG.md
COPY --from=builder /app/public/build /app/public/build
ENV PORT=20128 \
    SERVER_HOST=0.0.0.0 \
    DATA_DIR=/var/lib/9router \
    DB_CONNECTION=sqlite \
    DATABASE_URL="sqlite:///var/lib/9router/9router.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000" \
    REQUIRE_LOGIN=true
USER 9router
EXPOSE 20128
VOLUME ["/var/lib/9router"]
ENTRYPOINT ["9router"]
CMD ["migrate", "--force"]
