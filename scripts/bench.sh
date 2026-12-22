#!/bin/sh
# One benchmark run: the daemon standing in for the browser, plus the game. Takes about 75 seconds.
# Environment: CPUS, FPS, VIEW, MEM, HEAP, LIMIT (seconds), CAPTURE (a file to keep the game's stream in).
cd "$(dirname "$0")/.." && mkdir -p run
sock=run/relay.sock
${CPUS:+taskset -c "$CPUS"} daemon/target/release/weblauncher measure --socket $sock --report run/report.json ${CAPTURE:+--capture "$CAPTURE"} > run/bench.log 2>&1 &
daemon=$!
trap 'kill $game $daemon 2>/dev/null' EXIT
trap 'exit 130' INT TERM HUP
until [ -S $sock ]; do kill -0 $daemon 2>/dev/null || { cat run/bench.log; exit 1; }; sleep 0.1; done
timeout "${LIMIT:-110}" node scripts/game.mjs run -Dweblauncher.bench=true "$@" > run/game.log 2>&1 &
game=$!
wait $game
echo "game exit $?"
for _ in 1 2 3 4 5 6 7 8 9 10; do kill -0 $daemon 2>/dev/null || break; sleep 0.5; done
kill $daemon 2>/dev/null
cat run/bench.log
