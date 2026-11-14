# Hook scripts

Hooks are shell commands configured in Settings → Hooks (or `PATCH /api/v1/settings`
with `hooks: [{ "event": "package_finished", "command": "/scripts/ntfy.sh" }]`).
They run in the background; their output lands in the package log; their exit code never
changes what holsdir does.

| Event | When |
| --- | --- |
| `links_added` | links were checked and grouped into a (staged) package |
| `package_queued` | a package was confirmed into the download queue |
| `download_started` | the first file of a package started |
| `file_done` | a file finished downloading (`HOLSDIR_FILE_NAME`) |
| `download_done` | all files of a package are downloaded |
| `extraction_done` | an archive set was extracted (`HOLSDIR_ARCHIVE`) |
| `extraction_failed` | an archive set failed (`HOLSDIR_ARCHIVE`, `HOLSDIR_REASON`) |
| `package_finished` | downloaded, extracted, moved to its final directory |
| `package_failed` | finished with problems (`HOLSDIR_REASON`) |
| `queue_empty` | nothing left to download |
| `*` | every event |

Every hook gets `HOLSDIR_EVENT`, `HOLSDIR_DOWNLOAD_DIR` and, for package events,
`HOLSDIR_PACKAGE_ID`, `HOLSDIR_PACKAGE_NAME`, `HOLSDIR_PACKAGE_DIR`. The full event is on
stdin as JSON (`{"event": ..., "package": {...files, archives...}}`). The working directory
is the package directory when it exists.

With Docker, mount the scripts (e.g. `-v ./hooks:/scripts:ro`) and make them executable.
