#!/bin/sh
# Builds everything into one program: the mod, the interface, then the daemon with both inside.
#   build.sh         daemon/target/release/weblauncher
#   build.sh musl    daemon/target/x86_64-unknown-linux-musl/release/weblauncher, for any Linux
set -e
cd "$(dirname "$0")/.."
node scripts/game.mjs build
(cd ui && { [ -d node_modules ] || npm ci; } && npm run build)
cd daemon
if [ "$1" = musl ]; then
  CC_x86_64_unknown_linux_musl=gcc cargo build --release --target x86_64-unknown-linux-musl
else
  cargo build --release
fi
