# Make sure RUST_VERSION matches the Rust version available to you.
ARG RUST_VERSION=1.98
ARG APP_NAME=cloud_surf

################################################################################
# Build stage
################################################################################
FROM docker.io/library/rust:${RUST_VERSION}-alpine AS build
ARG APP_NAME
WORKDIR /app

RUN apk add --no-cache clang lld musl-dev git

RUN --mount=type=bind,source=src,target=src \
    --mount=type=bind,source=build.rs,target=build.rs \
    --mount=type=bind,source=Cargo.toml,target=Cargo.toml \
    --mount=type=bind,source=Cargo.lock,target=Cargo.lock \
    --mount=type=cache,target=/app/target/ \
    --mount=type=cache,target=/var/cache/cargo \
    CARGO_HOME=/var/cache/cargo cargo build --locked --release && \
    cp ./target/release/$APP_NAME /bin/server

################################################################################
# Runtime stage
################################################################################
FROM docker.io/library/alpine:3.20 AS final

# su-exec lets the start script fix the data volume's ownership as root and
# then run the server as the unprivileged appuser.
RUN apk add --no-cache ca-certificates su-exec

ARG UID=10001
RUN adduser \
    --disabled-password \
    --gecos "" \
    --home "/nonexistent" \
    --shell "/sbin/nologin" \
    --no-create-home \
    --uid "${UID}" \
    appuser
COPY --from=build /bin/server /bin/server
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh

# Accounts, Marie's memory and owner's manuals live on a persistent volume at
# /data (git-ignored locally; never baked into the image).
ENV HUD_BIND_HOST=0.0.0.0 \
    HUD_ACCOUNTS_PATH=/data/accounts.json \
    HUD_MEMORY_PATH=/data/rider_memory.json \
    HUD_GARAGE_PATH=/data/garage.json \
    HUD_RIDES_PATH=/data/rides.json \
    HUD_COMMUNITY_PATH=/data/community.json \
    HUD_MUSIC_PATH=/data/music.json \
    HUD_MANUALS_DIR=/data/manuals
EXPOSE 8787

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["/bin/server", "hud-server", "8787"]
