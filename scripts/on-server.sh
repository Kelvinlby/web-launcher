#!/bin/sh
# Runs the test build on a server. Copied there as run.sh by scripts/vps.sh.
#   run.sh bench    fixed scenes with nobody watching, about 75 s: is the CPU fast enough?
#   run.sh play     the real thing on this server's localhost:8770, until Ctrl+C
# Environment: HEAP (1G), MEM (2G; at least 1G above HEAP), PORT (8770), W and H (1920x1080); FPS (60) and VIEW (12) count only on the first run.
case "$1" in bench|play) ;; *) sed -n '2,5p' "$0"; exit 2 ;; esac
cd "$(dirname "$0")" && mkdir -p run || exit 1
sock=run/relay.sock
# The game and the daemon hold this too, so whatever is left of an earlier run also counts.
exec 9> run/lock || exit 1
flock -n 9 || { echo "a run is still going here; stop it first: pkill -f $PWD/run/relay.sock; pkill -f $sock" >&2; exit 1; }

# Keeps the game from taking the whole server's memory, where systemd lets us.
cap() {
  user=--user; [ "$(id -u)" = 0 ] && user=
  if systemd-run $user --scope -q true 2>/dev/null; then
    systemd-run $user --scope -q -p MemoryMax="${MEM:-2G}" -p MemorySwapMax=0 "$@"
  else
    echo "note: no memory limit, systemd-run does not work here" >&2
    "$@"
  fi
}
await() {
  until [ -S $sock ]; do kill -0 "$1" 2>/dev/null || { cat "$2"; exit 1; }; sleep 0.2; done
}
cleanup() { kill $daemon 2>/dev/null; pkill -f "java.*weblauncher.socket=$PWD/run/relay.sock" 2>/dev/null; rm -f $sock; }
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

rm -f $sock
case "$1" in
  bench)
    ./weblauncher measure --socket $sock --report run/report.json > run/bench.log 2>&1 &
    daemon=$!
    await $daemon run/bench.log
    cap timeout --foreground "${LIMIT:-300}" ./game.sh -Dweblauncher.bench=true > run/game.log 2>&1
    code=$?
    sleep 1
    { grep -m1 'model name' /proc/cpuinfo; echo "cores: $(nproc)"; grep MemTotal /proc/meminfo; echo "load now: $(cat /proc/loadavg)"; echo "game exit: $code"; cat run/bench.log; } | tee run/result.txt
    [ $code = 0 ] || tail -20 run/game.log
    ;;
  play)
    ./weblauncher watch --port "${PORT:-8770}" --socket $sock &
    daemon=$!
    await $daemon /dev/null
    cap ./game.sh > run/game.log 2>&1
    echo "the game ended; its log is run/game.log"
    ;;
esac
