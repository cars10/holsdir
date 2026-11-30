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
Without port forwarding, the extension in `extension/` sends Click'n'Load from `127.0.0.1:9666` to holsdir on another machine. It works at the network layer: `declarativeNetRequest` answers the `jdcheck.js` check and the Click'n'Load post the way JDownloader would, and a read-only `webRequest` listener picks up the links and posts them to holsdir from the extension, so pages are left untouched (no patched `fetch` or XHR). In Chrome, load it unpacked (`chrome://extensions`, developer mode). It also runs in Firefox 128+, including Firefox for Android: CI signs every change on main and publishes it at `https://github.com/cars10/holsdir/releases/download/extension/holsdir-clicknload.xpi` (install with "Install extension from file"). Click its icon, enter e.g. `http://192.168.1.10:9666` and save; Firefox then asks for access to all sites, which catching the requests needs. holsdir's port must then be published on the LAN (`-p 9666:9666`), which lets anyone on that network stage links.

## API

REST under `/api/v1`, documented at `/api/docs` (OpenAPI at `/api/openapi.json`). Create a token under Settings → API tokens, then:

```sh
curl -H "Authorization: Bearer $TOKEN" http://localhost:8080/api/v1/system
```

## Development

Everything builds and runs in Docker; the host only needs Docker and make.
Run `make dev` to start the environment.

## License

AGPL-3.0
