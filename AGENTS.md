# AGENTS.md

Notes for coding agents (and humans) working on holsdir. The README covers what holsdir is and how
to run it; this file covers how to change it.

## Layout

- `crates/holsdir` — server: `api/` (axum + utoipa handlers), `engine/` (scheduler, intake,
  accounts, extract, organize), `db/` (SQLite via sqlx), `events.rs` (the event bus).
- `crates/holsdir-hosters` — hoster/crawler plugins, DLC, Click'n'Load crypto.
- `e2e/` — Playwright tests of the finished image, see below.
- `web/` — Vue 3 SPA (Pinia, Tailwind), embedded into the binary. `web/src/api/schema.d.ts` is
  generated: never edit it by hand.

## Build and check

Everything runs in Docker through make; don't run cargo or npm on the host.

```sh
make test       # cargo test --workspace + vue-tsc + vitest
make lint       # cargo fmt --check, clippy -D warnings, vue-tsc
make fmt        # cargo fmt
make api        # after changing any API type or Event: regenerates openapi.json and schema.d.ts
make web-build  # production build of the UI
make e2e        # the production image in a real browser; ARGS="organize" or ARGS="-g duplicate" for a part
```

Run `make api`, then `make lint` and `make test`, before calling a change done.

### End-to-end tests (`e2e/`)

- Each test starts its own holsdir from the production image and can stop, kill and restart it
  (`support/holsdir.ts`). Everything runs in parallel, so nothing may depend on another test.
- `hosters/server.js` stands in for every outside service under its real host name (DDownload,
  1fichier, TMDB, TVmaze, the DLC key service). There is no way out to the internet. `offer()` puts
  a file on offer there and makes it misbehave (`{ offline, errors, drops, hold, ... }`); a new
  hoster needs its pages added.
- Every server has a 1fichier premium account, or its files would wait for the free countdown. For a
  test without one: `test.use({ premium: false })`.
- Check what the user sees and what is on the disk (`tree()`), not only what the API says.
- `make e2e-live` (`live/`) goes through the real DDownload instead, with real traffic: the account
  and the archive's password (`HOLSDIR_LIVE_DDOWNLOAD_PASSWORD`) in `.env.test`, the links of one
  archive with one video in `links.txt`. Run it by hand, not on every change.
- Wait for a state, never for a time. For a new or changed test: `ARGS="flows --repeat-each=4"`.
- Traces of failed tests are in `e2e/results/traces`, holsdir's log is attached to the failure.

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

## Race conditions

Most of our worst bugs were races: deleted downloads, broken archives, accounts marked invalid.
For every change, ask: **what if something else happens between this read and this write, or
during this `await`?** Think of pause, remove, redownload, a second click, a second file starting
at the same moment, a finished extraction, a restart.

- **The scheduler loop owns packages.** Finishing, resuming, resetting and removing a package, and
  starting or stopping transfers, happen only there. Other tasks and API handlers send a `Cmd`
  (`Cmd::Extracted`, `Cmd::Finish`...). Never call into `engine/package.rs` from elsewhere.
- **Check in the write, not before it.** A check followed by a write is two steps. Put the
  condition into the SQL (`UPDATE ... WHERE status = 'pending'`), look at `rows_affected`, and
  handle "it changed meanwhile". See `claim_file`, `claim_organize`, `set_package_finished`,
  `archives::create`. Several statements that belong together go into one transaction.
- **Results of slow work may be out of date.** Store them only if what they are about is still
  the same: `set_file_check` compares the URL, `accounts::set_state` the login details.
- **Work on a package's folder must be stoppable.** Register it with a `CancellationToken` before
  claiming it. Remove and redownload change the rows first, then cancel and wait, then touch the
  folder (`extract::cancel_package`, `organize::cancel_package`). Stop quickly, since the loop
  waits, and check the token before deleting anything.
- **Files get their final name last**, once they are complete and checked. A stop or crash at any
  point must leave something the next run can go on from.
- **Announce through `emit_*`**, never `bus.send` with a package, file, account or archive you
  read earlier: clients would keep the older state if it arrives last.
- **Plugins are called in parallel**, for several files on one account. Shared state (sessions,
  cookies) needs one `tokio::sync::Mutex` around the whole "check, log in, store" step, as in
  `Ddownload::open_session`.
- Never hold a `std::sync::Mutex` across an `await`. Never wait for a `Cmd` reply inside the
  scheduler loop, or in work the loop waits for: that deadlocks.
- A fixed race gets a test that forces the bad timing (a slow server, a blocked read, two calls in
  `tokio::join!`), not one that hopes for it.

## Conventions

- Every state change goes to SQLite first, then the bus (`emit_file`, `emit_package`,
  `emit_account`).
- Log what happens through `Inner::log` / `engine::write_log` (package or global): it writes the
  UI log and the server output at once. Say where files went (full paths) and why things failed;
  never log secrets (passwords, keys, hook settings). Plain `tracing::` is for internals only.
- Comments explain why, not what. A known limitation gets a `shortcut: <limit>, <when to upgrade>`
  comment.
- Commit only when asked.
