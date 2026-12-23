#!/bin/sh
# Tries the current build on a server, over SSH. Needs nothing there but Linux on x86-64.
#   vps.sh launcher user@host   copies one file, starts the launcher there and opens a tunnel to it. It keeps running
#                               when you leave; run this again to update it or to get the tunnel back
#   vps.sh stop     user@host   stops it, and the game with it, after saving
#   vps.sh bench    user@host   copies a test build with Minecraft's files in it (about 500 MB, for your own server only)
#                               and measures fixed scenes there, about 2 minutes. Stop the launcher first
# Settings go after the host: PORT=8771, OFFLINE_ONLY=1, HOST=mc.example.ts.net, and for bench HEAP=2G MEM=3G (MEM, for the whole game, is 1G above HEAP).
set -e
cd "$(dirname "$0")/.."
task=$1 host=$2
usage() { sed -n '3,8p' "$0"; exit 2; }
[ -n "$host" ] || usage
shift 2
port=8770 offline_only= serve_host=
for setting in "$@"; do
  case "$setting" in
    PORT=*) port=${setting#PORT=} ;;
    HOST=*) serve_host="--host ${setting#HOST=}" ;;
    OFFLINE_ONLY=1|OFFLINE_ONLY=true|OFFLINE_ONLY=yes) offline_only=--offline-only ;;
    OFFLINE_ONLY=|OFFLINE_ONLY=0|OFFLINE_ONLY=false|OFFLINE_ONLY=no) offline_only= ;;
  esac
done
binary=daemon/target/x86_64-unknown-linux-musl/release/weblauncher
# Asks the running launcher to stop, which saves the game, and waits for it.
stop='pid=$(cat ~/web-launcher/pid 2>/dev/null) && [ "$(readlink /proc/$pid/exe | cut -d" " -f1)" = "$(readlink -f ~/web-launcher/weblauncher)" ] && kill $pid && while kill -0 $pid 2>/dev/null; do sleep 0.5; done; rm -f ~/web-launcher/pid'

case "$task" in
  launcher)
    scripts/build.sh musl
    ssh "$host" 'mkdir -p ~/web-launcher && cat > ~/web-launcher/new' < $binary
    ssh "$host" "$stop; cd ~/web-launcher && mv new weblauncher && chmod 755 weblauncher &&
      { setsid nohup ./weblauncher serve --port $port $offline_only $serve_host > log 2>&1 < /dev/null 9>&- & echo \$! > pid; } && sleep 2 && cat log"
    echo "Open the address above on this computer. Ctrl+C closes only the tunnel."
    exec ssh -N -o ExitOnForwardFailure=yes -L "127.0.0.1:$port:127.0.0.1:$port" "$host"
    ;;
  stop) ssh "$host" "$stop" ;;
  bench)
    scripts/build.sh musl
    node scripts/game.mjs bundle
    tar -C dist/test -cz . | ssh "$host" 'mkdir -p web-launcher-test && cd web-launcher-test && rm -rf libraries java && tar xz && echo "copied to $PWD"'
    ssh -t "$host" "cd web-launcher-test && env $* ./run.sh bench"
    ;;
  *) usage ;;
esac
