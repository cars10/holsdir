#!/bin/sh
# Ask Sonarr or Radarr to import a finished package. Event: package_finished
# Set ARR_URL (e.g. http://sonarr:8989) and ARR_API_KEY; ARR_COMMAND is
# DownloadedEpisodesScan (Sonarr, default) or DownloadedMoviesScan (Radarr).
: "${ARR_URL:?set ARR_URL}" "${ARR_API_KEY:?set ARR_API_KEY}"
cmd="${ARR_COMMAND:-DownloadedEpisodesScan}"
curl -fsS -X POST "$ARR_URL/api/v3/command" \
  -H "X-Api-Key: $ARR_API_KEY" -H "Content-Type: application/json" \
  -d "{\"name\":\"$cmd\",\"path\":\"$HOLSDIR_PACKAGE_DIR\"}"
