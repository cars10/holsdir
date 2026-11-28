# holsdir

claude --resume d1621cd1-fa46-4477-a766-6ef97cc7ab21

A fast, lightweight, self-hosted download manager for share hosters. Rust backend, SQLite, optional Vue web UI. One Docker image or one static binary.

> Early development: M0 (foundation), M1 (download engine), M2 (hosters, accounts, link intake) and M3 (extraction, hooks) are done. Pre-release: the database schema may still be reset between milestones. See the [design doc](https://claude.ai/artifact/HMCucWV1H1Dmc74XLao4Jn) and `docs/mockups/`.

## Run

```sh
docker build -t holsdir .
docker run -d -p 8080:8080 -p 127.0.0.1:9666:9666 -v holsdir-data:/data -v /path/to/downloads:/data/downloads holsdir
docker logs <container>   # shows the one-time setup token
```

Open http://localhost:8080, enter the setup token and choose the admin password.

## Configuration

Bootstrap settings come from environment variables, which override an optional `config.toml` (path in `HOLSDIR_CONFIG`). Everything else, including the download folder (default: `downloads` in the data folder), is configured at runtime through the UI or API.

| Variable | Default | |
| --- | --- | --- |
| `HOLSDIR_BIND` | `0.0.0.0:8080` | Listen address |
| `HOLSDIR_DATA_DIR` | `./data` (`/data` in Docker) | Database and state |
| `HOLSDIR_WEBUI` | `enabled` | `disabled` serves only the API |
| `HOLSDIR_AUTH` | `enabled` | `disabled` only behind an authenticating reverse proxy |
| `HOLSDIR_LOG` | `info` | Log filter, e.g. `info,holsdir=debug` |
| `HOLSDIR_CLICKNLOAD` | `enabled` | Click'n'Load listener (see below) |
| `HOLSDIR_CLICKNLOAD_BIND` | `127.0.0.1:9666` (`0.0.0.0:9666` in Docker) | Click'n'Load listen address |

## Hosters and accounts

| Service | Premium | Free mode |
| --- | --- | --- |
| 1fichier | API key (premium accounts) | yes (one file at a time, wait times) |
| DDownload | username + password | needs captcha — not supported |

Downloads are routed premium account → debrid → free mode. Accounts are checked when added and every 6 hours; credentials are encrypted with a key stored outside the database (`HOLSDIR_SECRET_KEY`, `HOLSDIR_SECRET_KEY_FILE`, or `<data dir>/secret.key` — back it up with the database).

Added links are checked and grouped into packages in a staging area (Add links page) until confirmed; enable *auto confirm* in Settings or pass `autostart: true` to skip that. DLC containers can be uploaded there too.

**Click'n'Load**: link sites with a Click'n'Load button send their links to holsdir as they would to JDownloader (plain, encrypted v2, and DLC). Sites post to `127.0.0.1:9666` *in your browser*, so holsdir must be reachable there: run it on the same machine, or forward the port from the machine holsdir runs on (`ssh -NL 9666:localhost:9666 server`). Click'n'Load has no authentication, so its links always land in the staging area and never start on their own, even with *auto confirm*. Keep the port on loopback; if JDownloader already holds it, holsdir logs a warning and runs without it.

Without port forwarding, the Chrome extension in `extension/` redirects `127.0.0.1:9666` to holsdir on another machine: load it unpacked (`chrome://extensions`, developer mode), click its icon and enter e.g. `http://192.168.1.10:9666`. holsdir's port must then be published on the LAN (`-p 9666:9666`), which lets anyone on that network stage links.

## Extraction and hooks

Archives (multi-part RAR, split 7z/zip, single archives) are extracted as soon as all their parts are downloaded, archives inside archives too (default depth 5). Passwords are tried in this order: the package password, then the global list (Settings → Extraction), most recently successful first. Archive parts are deleted afterwards (or kept / moved to `.trash`). Archives with paths escaping the package folder are refused.

Extraction uses 7-Zip (`7zz`, or `7z` with the RAR codec). The Docker image ships Debian's `7zip` + `7zip-rar`; for the standalone binary install 7-Zip yourself (e.g. `apt install 7zip 7zip-rar` from Debian non-free).

Hooks run shell commands on events (package finished, extraction failed, …) — see [`examples/hooks`](examples/hooks) for the event list and ready-made scripts (ntfy, Sonarr/Radarr rescan, permissions).

## API

REST under `/api/v1`, documented at `/api/docs` (OpenAPI at `/api/openapi.json`). Create a token under Settings → API tokens, then:

```sh
curl -H "Authorization: Bearer $TOKEN" http://localhost:8080/api/v1/system
```

## Development

| Command | |
| --- | --- |
| `make dev` | Docker stack: backend :8080 (rebuilds on change), UI :5173 (hot reload) |
| `make run` / `make web` | Same without Docker, in two terminals |
| `make test`, `make lint` | Rust tests + clippy + fmt, Vue typecheck |
| `make api` | Regenerate `web/openapi.json` and the TS client types after API changes |
| `cargo test -p holsdir-hosters --test live -- --ignored` | Live plugin tests against the real services; credentials via env or `.env.test` (see `crates/holsdir-hosters/tests/live.rs`) |
| `make build`, `make image` | Release binary with embedded UI / production image |
| `cargo run -p holsdir --example testserver` | Local file server for engine testing (range/no-range, throttling, drops, errors) |

Layout: `crates/holsdir` (the app: binary + library, embeds `web/dist`; modules `api` (axum routes, auth, WebSocket, OpenAPI), `engine` (scheduler, chunked downloads, rate limits, routing, link intake, extraction), `db` (SQLite, migrations), plus config, settings, events and shared types at the root), `crates/holsdir-hosters` (hoster/debrid plugins, DLC; no dependency on the app), `web/` (Vue 3 + Vite + Tailwind).

## License

AGPL-3.0
