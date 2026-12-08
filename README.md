# holsdir

A fast, lightweight, self-hosted download manager for share hosters. 

| Service | Premium | Free mode |
| --- | --- | --- |
| DDownload | username + password | - |
| 1fichier | API key (premium accounts) | yes (one file at a time, wait times) |

## Run

Make sure your `data`-dir for holsdir, your `downloads`  and your `media` folde exist:

```sh
mkdir -p data /path/to/downloads /path/to/media
```

### Setup

Get your user id and group id: 

```bash
id -u && id -g
```

```yaml
services:
  holsdir:
    image: ghcr.io/cars10/holsdir
    container_name: holsdir
    restart: unless-stopped
    user: "1000:1000"         # your id -u:id -g
    ports:
      - "8080:8080"           # web ui and api
      - "9666:9666"           # click'n load, optional
    volumes:
      - ./data:/holsdir/data
      - /path/to/downloads:/holsdir/downloads
      - /path/to/media:/holsdir/media # optional
```

Then open http://IP.OF.YOUR.NAS:8080 .

### Forgot your password?

```sh
docker exec -it holsdir holsdir reset-password
```

This sets a new admin password and logs out every browser. API tokens keep working.

## Configuration

You can pass the following environment variables via docker:

| Variable | Default | Info |
| --- | --- | --- |
| `HOLSDIR_WEBUI_ENABLED` | `true` | `false` serves only the API |
| `HOLSDIR_CLICKNLOAD_ENABLED` | `true` | Enable Click'n'Load listener |
| `HOLSDIR_CLICKNLOAD_BIND` | `0.0.0.0:9666` | Click'n'Load listen address |
| `HOLSDIR_LOG` | `info` | Log filter, e.g. `info,holsdir=debug` |

## Click'n'Load
To use Click'n'Load you either need to forward port `9666` to your local machine or use the browser extension.
After installing, click the icon and enter your holsdir address (e.g. `http://192.168.1.10:9666`).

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

Settings, hooks, logs and API tokens are only available in the web UI, not with a token.

## Development

Everything builds and runs in Docker; the host only needs Docker and make.
Run `make dev` to start the environment.

## License

AGPL-3.0
