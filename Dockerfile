# Production image: the binary with the web UI embedded, on Debian for 7-Zip with RAR support
# (Alpine's 7zip package is built without the RAR codec). The build stage is Debian too, so the
# binary matches the runtime's glibc; Alpine's musl-built rustc compiles about 2-3x slower.

FROM node:26-alpine AS web
RUN npm install -g npm@12.2.3
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1.100-trixie AS chef
RUN cargo install cargo-chef --locked
WORKDIR /src

FROM chef AS plan
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo chef prepare --recipe-path recipe.json

# Dependencies compile in their own layer, which only changes with Cargo.toml/Cargo.lock. Unlike
# cache mounts, layers survive in CI's layer cache, so a code change only recompiles our crates.
FROM chef AS build
# `demo` only for the website screenshots (holsdir.dev); releases build without features.
ARG FEATURES=""
COPY --from=plan /src/recipe.json recipe.json
RUN cargo chef cook --release --locked -p holsdir ${FEATURES:+--features $FEATURES} --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY --from=web /web/dist web/dist
RUN cargo build --release --locked -p holsdir ${FEATURES:+--features $FEATURES} \
    && cp target/release/holsdir /usr/local/bin/holsdir

# Everything around the binary; the E2E tests put their browser on top of this (see e2e/Dockerfile).
FROM debian:trixie-slim AS runtime
# 7zip-rar lives in Debian's non-free component; mediainfo reads quality tags for organizing.
# util-linux brings ionice for low priority extraction.
# curl, wget and jq are for user hooks (`sh -c`), which typically call a webhook or an API.
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends 7zip 7zip-rar mediainfo util-linux ca-certificates curl wget jq \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /holsdir/data /holsdir/downloads /holsdir/media \
    && chmod 777 /holsdir/data /holsdir/downloads /holsdir/media
# No fixed user: run it with `user:` / `--user` so the files belong to the host user. The folders
# are open to any uid for when they aren't bind-mounted (named volumes copy these permissions).
# glibc gives every tokio worker thread its own malloc arena; two halve the RAM while downloading
# (~150 MB -> ~80 MB at 250 MB/s in holsdir.dev's benchmark) at the same speed and CPU.
ENV MALLOC_ARENA_MAX=2

FROM runtime
COPY --from=build /usr/local/bin/holsdir /usr/local/bin/holsdir
VOLUME ["/holsdir/data"]
EXPOSE 8080 9666
HEALTHCHECK --interval=30s --timeout=5s CMD ["holsdir", "health"]
ENTRYPOINT ["holsdir"]
