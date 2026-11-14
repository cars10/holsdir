#!/bin/sh
# Push notification via ntfy (https://ntfy.sh). Event: package_finished, package_failed
# Set NTFY_URL, e.g. https://ntfy.sh/my-holsdir-topic
: "${NTFY_URL:?set NTFY_URL}"
case "$HOLSDIR_EVENT" in
  package_failed) title="Failed: $HOLSDIR_PACKAGE_NAME"; prio=high ;;
  *)              title="Done: $HOLSDIR_PACKAGE_NAME";   prio=default ;;
esac
curl -fsS -H "Title: $title" -H "Priority: $prio" -d "${HOLSDIR_REASON:-$HOLSDIR_PACKAGE_DIR}" "$NTFY_URL"
