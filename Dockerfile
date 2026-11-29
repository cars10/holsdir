# Production image: static musl binary with the web UI embedded, on Debian for 7-Zip with
# RAR support (Alpine's 7zip package is built without the RAR codec).

FROM node:24-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY --from=web /web/dist web/dist
RUN cargo build --release --locked -p holsdir

FROM debian:trixie-slim
# 7zip-rar lives in Debian's non-free component; mediainfo reads quality tags for organizing.
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends 7zip 7zip-rar mediainfo ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home holsdir \
    && mkdir -p /data \
    && chown holsdir:holsdir /data
COPY --from=build /src/target/release/holsdir /usr/local/bin/holsdir
USER holsdir
# Click'n'Load listens on all container interfaces; publish it on the host's loopback only
# (-p 127.0.0.1:9666:9666), since the protocol has no authentication.
ENV HOLSDIR_DATA_DIR=/data \
    HOLSDIR_CONFIG=/data/config.toml \
    HOLSDIR_CLICKNLOAD_BIND=0.0.0.0:9666
# Downloads go to /data/downloads unless another folder is set under Settings → Downloads.
VOLUME ["/data"]
EXPOSE 8080 9666
HEALTHCHECK --interval=30s --timeout=5s CMD ["holsdir", "health"]
ENTRYPOINT ["holsdir"]
