#!/bin/sh
# Live session: the daemon on http://localhost:8770 and the game behind it. Stop with scripts/stop.sh.
# Environment: PORT, DELAY (ms each way, for testing), and what game.mjs takes.
cd "$(dirname "$0")/.." && mkdir -p run && sh scripts/stop.sh
daemon/target/release/weblauncher watch --port "${PORT:-8770}" --delay "${DELAY:-0}" --socket run/relay.sock > run/server.log 2>&1 &
daemon=$!
until [ -S run/relay.sock ]; do kill -0 $daemon 2>/dev/null || { cat run/server.log; exit 1; }; sleep 0.1; done
node scripts/game.mjs run "$@" > run/game.log 2>&1 &
