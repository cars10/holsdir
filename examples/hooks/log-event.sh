#!/bin/sh
# Append every event as one JSON line, handy for debugging hooks. Event: *
# Set HOOK_LOG (default: $HOLSDIR_DOWNLOAD_DIR/holsdir-events.jsonl).
out="${HOOK_LOG:-$HOLSDIR_DOWNLOAD_DIR/holsdir-events.jsonl}"
{ tr -d '\n'; echo; } >> "$out"
