# NAS SETUP

My NAS Setup:

* nvme on `/mnt/fastlane`, used for downloads
* hdd on `/mnt/data`, used for data

My holsdir Setup:

```yaml
services:
  holsdir:
    image: ghcr.io/cars10/holsdir
    container_name: holsdir
    restart: unless-stopped
    user: "3000:3000"
    environment:
      JELLYFIN_URL: $JELLYFIN_URL
      JELLYFIN_APIKEY: $JELLYFIN_APIKEY
    ports:
      - "8080:8080"           # web ui and api
      - "9666:9666"           # click'n load
    volumes:
      - ./volumes/data:/data
      - /mnt/fastlane/downloads:/holsdir/downloads
      - /mnt/data/media:/holsdir/media
      - ./refresh_jellyfin.sh:/scripts/refresh_jellyfin.sh
```

My Settings in holsdir:

| Setting | Value |
| --- | --- |
| Download foler | `/holsdir/downloads` |
| Extract to | `/holsdir/media/Extracted` | 
| Organize - Movies folder | `/holsdir/media/Filme` |
| Organize - Series folder | `/holsdir/media/Serien` |
| Organize - Unsorted folder | `/holsdir/media/Unsorted` |

## Why

Performance!

```mermaid
flowchart TB
  net((Hoster)) -->|download| dl

  subgraph nvme["nvme · /mnt/fastlane"]
    dl["/holsdir/downloads/package/<br/>archives"]
  end

  subgraph hdd["hdd · /mnt/data"]
    ex["/holsdir/media/Extracted/package/"]
    movies["/holsdir/media/Filme"]
    series["/holsdir/media/Serien"]
    unsorted["/holsdir/media/Unsorted"]
  end

  dl -->|"extract: read nvme, write hdd once"| ex
  ex -->|"organize: move on same disk (rename, no copy)"| movies
  ex --> series
  ex --> unsorted
  movies & series & unsorted -.->|"package_organized hook"| jf[Jellyfin refresh]
```

- downloads land on the fast nvme
- i unpack to the hdd - the hdd only gets written once, archives are quickly read on the nvme
- the organize step just moves from one folder on the hdd (`/holsdir/media/Extracted/package/`) to another (`/holsdir/media/Filme`)

If you only have one drive/pool you can just skip setting the `Extract to` to another value, because all data is on the same drive/pool anyway.
