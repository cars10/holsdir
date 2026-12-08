# AGENTS.md

Notes for coding agents (and humans) working on holsdir. The README covers what holsdir is and how
to run it; this file covers how to change it.

## Layout

- `crates/holsdir` — server: `api/` (axum + utoipa handlers), `engine/` (scheduler, intake,
  accounts, extract, organize), `db/` (SQLite via sqlx), `events.rs` (the event bus).
- `crates/holsdir-hosters` — hoster/crawler plugins, DLC, Click'n'Load crypto.
- `web/` — Vue 3 SPA (Pinia, Tailwind), embedded into the binary. `web/src/api/schema.d.ts` is
  generated: never edit it by hand.

## Build and check

Everything runs in Docker through make; don't run cargo or npm on the host.

```sh
make test       # cargo test --workspace + vue-tsc
make lint       # cargo fmt --check, clippy -D warnings, vue-tsc
make fmt        # cargo fmt
make api        # after changing any API type or Event: regenerates openapi.json and schema.d.ts
make web-build  # production build of the UI
```

Run `make api`, then `make lint` and `make test`, before calling a change done.

## #1 goal: fast and responsive

The UI must never make the user wait without feedback, and never invite a second click because
they're unsure whether the first one worked.

**Normal button clicks** (DB-only actions: rename, toggles, pause, remove, confirm, settings
saves...): disable the button while the request runs and re-enable it when the reply arrives. Use
`useBusy()` from `web/src/busy.ts`:

```ts
const { busy, run } = useBusy()
const save = () => run('save', () => api.PATCH(...))
// <button :disabled="busy('save')">
```

Give actions that change the same thing one shared key, so they can't run at once (e.g. one key
for all ↑/↓ moves in a queue, since a second move would read old priorities). No optimistic
updates and no WebSocket plumbing for these.

**Actions that wait on a third party** (hoster link checks, folder crawls, the DLC key service,
account logins) must not block the HTTP reply. Start the work in a task, reply right away, and
report progress and the result on the event bus (`crates/holsdir/src/events.rs`). The WebSocket
(`api/ws.rs`) forwards every event, and `web/src/stores/live.ts` keeps the UI state. Existing
examples:

| Work | Events | Where |
| --- | --- | --- |
| Adding links / DLC (`background: true`) | `intake`, packages, `intake_done` | `engine/intake.rs` (`start_links`, `start_dlc`, `track`) |
| Re-checking links | `links_checking`, then `file` per link | `Engine::check_in_background` |
| Account login checks | `account_checking`, then `account` | `engine/accounts.rs` (`check_in_background`) |

Rules for these:
- Anything a client needs after a reload goes into the `snapshot` event too (see `intakes`,
  `accounts`). The client throws away its state on every snapshot.
- Run the work in `tokio::spawn`, not in the request future: a client that disconnects must not
  cancel it halfway.
- Errors that happen after the reply belong in the result event (`intake_done.error`), not only in
  the HTTP response.
- API token clients may still want the old blocking reply, so keep it the default (as with
  `background` on `POST /packages`).
- Never send secrets on the bus. The WebSocket is also reachable with an API token, and settings
  (hooks, TMDB key), logs (hook output) and tokens are session-only (`auth::session_only`).

**Backend hot paths:** the scheduler (`engine/scheduler.rs`) is a single loop. Anything slow
inside a `Cmd` handler (network, deleting big folders) holds up every other pause, remove and
reorder command. Keep it out of there.

## Conventions

- Every state change goes to SQLite first, then the bus (`emit_file`, `emit_package`,
  `emit_account`).
- Log what happens through `Inner::log` / `engine::write_log` (package or global): it writes the
  UI log and the server output at once. Say where files went (full paths) and why things failed;
  never log secrets (passwords, keys, hook settings). Plain `tracing::` is for internals only.
- Comments explain why, not what. A known limitation gets a `shortcut: <limit>, <when to upgrade>`
  comment.
- Commit only when asked.
