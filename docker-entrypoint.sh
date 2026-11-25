#!/bin/sh
# Prepares the persistent data volume, then runs the server as appuser.
set -eu
mkdir -p /data/manuals
# A freshly attached volume is owned by root; give the server its data.
chown -R appuser:appuser /data
chmod 700 /data
exec su-exec appuser "$@"
