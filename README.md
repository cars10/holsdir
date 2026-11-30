# holsdir

A fast, lightweight, self-hosted download manager for share hosters.

## Run

Create the folders first, as the user that should own the files (Docker would create missing ones
as root, and holsdir could not write to them):

```sh
mkdir -p data /path/to/downloads /path/to/media
id -u && id -g   # the ids for --user / user: below
```

```sh
docker run -d \
           --user 1000:1000 \
           -p 8080:8080 \ # web ui and api
           -p 9666:9666 \ # click'n load
           -v ./data:/holsdir/data \
           -v /path/to/downloads:/holsdir/downloads \
           -v /path/to/media:/holsdir/media \
           ghcr.io/cars10/holsdir
```

Or with Docker Compose:

```yaml
services:
  holsdir:
    image: ghcr.io/cars10/holsdir
    restart: unless-stopped
    user: "1000:1000"         # your id -u:id -g
    ports:
      - "8080:8080"           # web ui and api
      - "9666:9666"           # click'n load
    volumes:
      - ./data:/holsdir/data
      - /path/to/downloads:/holsdir/downloads
      - /path/to/media:/holsdir/media
```

Open http://localhost:8080, enter the setup token from the log and choose the admin password. A short
setup then walks through accounts, downloads, extraction and organizing.

Inside the container everything lives under `/holsdir`: `data` (database and secret key), `downloads`
and `media` (the library: `Movies`, `Series` and `Unsorted` by default, each folder can be changed in the
settings). Mount a volume on each, or files are lost when the container is recreated.

## Configuration

Bootstrap settings come from environment variables. Everything else, including the download folder, is configured at runtime through the UI.

| Variable | Default | Info |
| --- | --- | --- |
| `HOLSDIR_BIND` | `0.0.0.0:8080` | Listen address |
| `HOLSDIR_WEBUI_ENABLED` | `true` | `false` serves only the API |
| `HOLSDIR_LOG` | `info` | Log filter, e.g. `info,holsdir=debug` |
| `HOLSDIR_CLICKNLOAD_ENABLED` | `true` | Click'n'Load listener (see below) |
| `HOLSDIR_CLICKNLOAD_BIND` | `0.0.0.0:9666` | Click'n'Load listen address |

## Hosters and accounts

| Service | Premium | Free mode |
| --- | --- | --- |
| DDownload | username + password | needs captcha — not supported |
| 1fichier | API key (premium accounts) | yes (one file at a time, wait times) |


## Click'n'Load
To use Click'n'Load you either need to forward port `9666` to your local machine or use the browser extension.
After installing, click its icon, enter your holsdir address (e.g. `http://192.168.1.10:9666`), save, and allow access to all sites.

1. **Firefox** (desktop and Android): download [holsdir-clicknload.xpi](https://github.com/cars10/holsdir/releases/download/extension/holsdir-clicknload.xpi).
   - Desktop: open it in Firefox and confirm the install.
   - Android: download it in Firefox, tap the logo 5 times in Settings → About Firefox, then use the new "Install extension from file" entry in Settings.

   Firefox doesn't update extensions installed from a file: install it again for a newer version.
2. **Chrome**: download [holsdir-clicknload-chrome.zip](https://github.com/cars10/holsdir/releases/download/extension/holsdir-clicknload-chrome.zip) and unzip it. Open `chrome://extensions`, turn on Developer mode, click "Load unpacked" and pick the unzipped `holsdir-clicknload` folder. Keep the folder: Chrome loads the extension from it.

## API

REST under `/api/v1`, documented at `/api/docs` (OpenAPI at `/api/openapi.json`). Create a token under Settings → API tokens, then:

```sh
curl -H "Authorization: Bearer $TOKEN" http://localhost:8080/api/v1/system
```

## Homepage widget

`GET /api/v1/stats` sums up holsdir for dashboards. Show it in [homepage](https://gethomepage.dev)
with its `customapi` widget and an API token from Settings → API tokens, in `services.yaml`:

```yaml
- Downloads:
    - holsdir:
        href: http://holsdir:8080
        icon: mdi-download
        widget:
          type: customapi
          url: http://holsdir:8080/api/v1/stats
          refreshInterval: 5000
          headers:
            Authorization: Bearer your-api-token
          mappings:
            - { field: speed, label: Speed, format: bytes, suffix: /s }
            - { field: queued, label: Queue, format: number }
            - { field: eta_secs, label: Time Left, format: duration }
            - { field: free, label: Free, format: bytes }
```

Swap in any of these fields (homepage fits about four blocks in a row):

| Field | Format | Shows |
| --- | --- | --- |
| `speed` | `bytes`, `suffix: /s` | Download speed in bytes/s |
| `paused` | `text` | Whether the queue is paused; add `remap: [{ value: true, to: Paused }, { value: false, to: Running }]` |
| `downloading` | `number` | Files downloading now |
| `queued` | `number` | Files waiting for a slot, a retry or a hoster wait time (paused files don't count) |
| `failed` | `number` | Failed or offline files |
| `packages` | `number` | Packages not finished yet |
| `staged` | `number` | Packages waiting in the link grabber |
| `extracting` | `number` | Archive sets extracting or waiting to |
| `bytes_left` | `bytes` | Left to download (files whose size is known) |
| `eta_secs` | `duration` | Time left at the current speed; empty while nothing downloads |
| `free` | `bytes` | Free space where downloads go |
| `accounts_failing` | `number` | Enabled accounts with wrong logins or expired premium |

The endpoint takes any API token; holsdir has no read-only tokens, so keep the dashboard's config
private.

## Development

Everything builds and runs in Docker; the host only needs Docker and make.
Run `make dev` to start the environment.

## License

AGPL-3.0
