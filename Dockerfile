# Production image: static musl binary with the web UI embedded.

FROM node:24-alpine AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1.97-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY --from=web /web/dist web/dist
RUN cargo build --release --locked -p holsdir

FROM alpine:3.22
RUN adduser -D -u 1000 holsdir \
    && mkdir -p /data /downloads \
    && chown holsdir:holsdir /data /downloads
COPY --from=build /src/target/release/holsdir /usr/local/bin/holsdir
USER holsdir
ENV HOLSDIR_DATA_DIR=/data \
    HOLSDIR_DOWNLOAD_DIR=/downloads \
    HOLSDIR_CONFIG=/data/config.toml
VOLUME ["/data", "/downloads"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD wget -qO- http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["holsdir"]
