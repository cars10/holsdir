#!/bin/sh
# Refresh the Jellyfin library once files were moved into it. Event: package_organized
# Set JELLYFIN_URL (e.g. http://jellyfin:8096) and JELLYFIN_APIKEY.
: "${JELLYFIN_URL:?set JELLYFIN_URL}" "${JELLYFIN_APIKEY:?set JELLYFIN_APIKEY}"
echo "$HOLSDIR_PACKAGE_NAME:"
echo "$HOLSDIR_TARGETS"
curl -fsS -X POST "$JELLYFIN_URL/Library/Refresh" \
  -H "Authorization: MediaBrowser Token=$JELLYFIN_APIKEY"
