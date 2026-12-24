# syntax=docker/dockerfile:1
ARG APP_VERSION=unknown

FROM ubuntu:24.04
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
COPY --chmod=0755 9router /usr/local/bin/9router
COPY CHANGELOG.md /app/CHANGELOG.md
COPY public /app/public
COPY resources/views /app/resources/views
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
ENTRYPOINT ["9router"]
CMD ["migrate", "--force"]
