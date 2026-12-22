#!/bin/sh
# Stops what play.sh started, by the socket path only this project uses.
sock="$(cd "$(dirname "$0")/.." && pwd)/run/relay.sock"
pkill -f "weblauncher.socket=$sock"; pkill -f 'weblauncher watch .*--socket run/relay.sock'
for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -f "java.*weblauncher.socket=$sock" > /dev/null || break; sleep 0.5; done
rm -f "$sock"
