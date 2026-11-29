# holsdir

A fast, lightweight, self-hosted download manager for share hosters.

## Run

```sh
docker run -d \
           -p 8080:8080 \ # web ui and api
           -p 9666:9666 \ # click'n load
           -v ./data:/data \
           -v /path/to/downloads:/opt/downloads \
           -v /path/to/media:/opt/media \
           ghcr.io/cars10/holsdir
```

Or with Docker Compose:

```yaml
services:
  holsdir:
    image: ghcr.io/cars10/holsdir
    restart: unless-stopped
    ports:
      - "8080:8080"           # web ui and api
      - "9666:9666"           # click'n load
    volumes:
      - ./data:/data
      - /path/to/downloads:/opt/downloads
      - /path/to/media:/opt/media
```

Open http://localhost:8080, enter the setup token and choose the admin password. To organize finished
downloads into a media library, set the media folder to `/opt/media` under Settings → Organize.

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
Without port forwarding, the Chrome extension in `extension/` redirects `127.0.0.1:9666` to holsdir on another machine: load it unpacked (`chrome://extensions`, developer mode), click its icon and enter e.g. `http://192.168.1.10:9666`. holsdir's port must then be published on the LAN (`-p 9666:9666`), which lets anyone on that network stage links.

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
