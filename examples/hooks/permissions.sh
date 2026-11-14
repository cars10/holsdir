#!/bin/sh
# Fix ownership/permissions for other containers or users. Event: package_finished
# Set PERM_OWNER (e.g. 1000:1000) and/or PERM_MODE (e.g. u=rwX,g=rwX,o=rX).
[ -n "$PERM_OWNER" ] && chown -R "$PERM_OWNER" "$HOLSDIR_PACKAGE_DIR"
[ -n "$PERM_MODE" ] && chmod -R "$PERM_MODE" "$HOLSDIR_PACKAGE_DIR"
exit 0
