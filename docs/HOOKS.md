# Hooks

Hooks are shell commands configured in **Settings → Hooks**.

A hook that runs longer than the hook timeout (default 600 s, 1–86400) is killed.

## Events

| Event | When | Extra env |
| --- | --- | --- |
| `links_added` | links were checked and grouped into a (staged) package | |
| `package_queued` | a package was confirmed into the download queue | |
| `download_started` | the first file of a package started | |
| `file_done` | a file finished downloading | `HOLSDIR_FILE_NAME` |
| `download_done` | all files of a package are downloaded | |
| `extraction_done` | an archive set was extracted | `HOLSDIR_ARCHIVE` |
| `extraction_failed` | an archive set failed to extract | `HOLSDIR_ARCHIVE`, `HOLSDIR_REASON` (`password` if no known password works) |
| `package_finished` | downloaded, extracted, moved to its final directory | |
| `package_organized` | moved into the media library | `HOLSDIR_TARGETS` (one path per line) |
| `package_failed` | a package needs you: files are missing, an extraction failed, or organizing failed | `HOLSDIR_REASON` |
| `queue_empty` | nothing left to download | |
| `*` | every event | |

Additionally, all hooks get the following environment variables:


| Variable | Set for | Value |
| --- | --- | --- |
| `HOLSDIR_EVENT` | all events | the event name |
| `HOLSDIR_DOWNLOAD_DIR` | all events | the download directory |
| `HOLSDIR_PACKAGE_ID` | package events | package id |
| `HOLSDIR_PACKAGE_NAME` | package events | package name |
| `HOLSDIR_PACKAGE_DIR` | package events | the package's download folder |
| `HOLSDIR_EXTRACT_DIR` | package events | where its archives are extracted to |

Plus the event-specific variables from the table above. Every event except `queue_empty` is a
package event.

The scripts also receive the full event as JSON via `stdin`. The extra values are in it too, under their lowercase names:

```json
{
  "event": "extraction_failed",
  "package": { "id": "...", "name": "...", "files": [...], "archives": [...], ... },
  "archive": "movie.part1.rar",
  "reason": "password"
}
```

`package` is `null` for `queue_empty`.

**Working directory**: the package directory if it still exists, otherwise the download directory.

## Example scripts

### Refresh Jellyfin Library

Script `refresh_jellyfin.sh`:

```bash
#!/bin/sh
curl -fsS -X POST "$JELLYFIN_URL/Library/Refresh" \
  -H "Authorization: MediaBrowser Token=$JELLYFIN_APIKEY"
```

Mount via compose:

```yaml
volumes:
  - # existing config
  - ./refresh_jellyfin.sh:/scripts/refresh_jellyfin.sh
```

Add environment variables you need in the container:

```yaml
environment:
  JELLYFIN_URL: $JELLYFIN_URL
  JELLYFIN_APIKEY: $JELLYFIN_APIKEY
```

Put the values into `.env`

```
JELLYFIN_URL=""
JELLYFIN_APIKEY=""
```

Set executable flag:

```bash
sudo chmod +x refresh_jellyfin.sh
```

And setup hook in holsdir:
* event: `package_organized`
* script: `/scripts/refresh_jellyfin.sh`
