# Web Launcher

Runs the real Minecraft 26.3 (Fabric) on a server with no GPU or display, and lets its owner manage and play it from a
browser. The game's logic runs on the server; the picture is drawn by the browser's PC with WebGPU. The game goes on when the
browser closes, and any browser can pick it up again.

    game JVM + mod/  --unix socket-->  daemon/  --zstd over HTTP-->  web/ (WebGPU)
                     <--------------            <--WebSocket input--

- `mod/`: a render backend for the game that writes a command stream, plus browser input. SDL runs on its dummy driver, OpenAL on its null one. Needs no graphics libraries installed.
- `daemon/`: the one program that runs on the server. It follows the game's stream, remembers what a page that joins later needs (`mirror.rs`), translates shaders, encodes moving meshes, and serves everything on 127.0.0.1.
- `crates/launcher/`: installing the game, accounts, mods, settings, starting and stopping. `crates/auth/`: the login with two factors.
- `ui/`: the management interface. `web/`: the page that shows the game. `docs/API.md`: what they talk to.
- `tests/`: checks on recorded sessions.

## Running

Building needs Node 24, JDK 25, Rust, and for now an installed 26.3 in Prism Launcher's folder to compile the mod against (see `scripts/game.mjs`).

    scripts/build.sh
    daemon/target/release/weblauncher serve      # prints the address, and at first the link for setting up the login

The launcher downloads Minecraft itself, from Mojang and Fabric, into `~/.local/share/web-launcher` (`--data` for another folder).
When Mojang changes files of 26.3 to fix something, it fetches just those by itself; while nothing changes, starting the game downloads nothing.

Playing needs a Microsoft account that owns the game. Signing in needs a client ID that Mojang has approved. None is built in:
enter yours under Accounts, or preset it for everyone with `--microsoft-client-id ID` or `WEB_LAUNCHER_MICROSOFT_CLIENT_ID`.
For development without one, `--test-account` adds an account for singleplayer.

On a server, over an SSH tunnel:

    scripts/vps.sh launcher user@host
    scripts/vps.sh bench user@host      # is the CPU fast enough?

## Developing

`scripts/play.sh` starts a game from Prism Launcher's files and `weblauncher watch`, which only shows it, at
http://localhost:8770/play without a login; `scripts/stop.sh` ends both. `tests/slow-link.mjs` puts a slower network in between.
`npm run mock` in `ui/` serves the interface with made-up data.

## Checking

    CPUS=0,1 CAPTURE=captures/x.zst scripts/bench.sh                                     # about 85 s: fixed scenes, live
    weblauncher measure --from captures/x.zst --out run/x.zst --check                    # the same figures from a recording
    node tests/decode.mjs captures/x.zst run/x.zst                                       # the page decodes exactly that
    weblauncher measure --from captures/x.zst --out run/late.zst --join 700              # what a page gets that joins after 700 frames
    node tests/compare.mjs a.zst b.zst                                                   # two outputs, picture by picture, in a browser
    weblauncher replay captures/x.zst                                                    # watch a recording
    weblauncher shaders captures/x.zst                                                   # which shaders translate

`captures/sorted.zst` also has meshes that are drawn back to front with their own index buffers; `final.zst` has none.

## Results (2026-12-22, Ryzen 5 9600X, 1920x1080, 12 chunks, 60 fps)

The recording `final.zst`, through the Node relay of the prototype (in the first commit) and the daemon:

| Scene | Mbps, relay | Mbps, daemon | Codec ms p50 / p95, relay | Codec ms p50 / p95, daemon |
|---|---|---|---|---|
| Standing still | 3.6 | 3.6 | 0.12 / 0.22 | 0.01 / 0.02 |
| Spinning, new terrain appearing | 26.1 | 26.1 | 0.21 / 0.50 | 0.03 / 0.07 |
| Village | 9.3 | 9.2 | 0.58 / 0.83 | 0.09 / 0.12 |
| 100 mobs | 19.0 | 19.0 | 3.88 / 8.70 | 0.51 / 1.28 |
| Inventory over 100 mobs | 20.4 | 20.5 | 4.19 / 8.17 | 0.64 / 1.07 |
| Flying 33 blocks/s | 20.5 | 20.4 | 0.03 / 1.62 | 0.00 / 0.23 |

Live, game and daemon together on one core (two threads): 57 to 60 fps in every measured scene, 100 mobs costing 1.1 ms of codec and 3.9 ms of render thread a frame.

## Joining a running game

| | |
|---|---|
| Joining during loading | pixel-identical to a page that was there from the start |
| Joining later, in the recording | at most 88 of 2 million pixels differ visibly, the codec's usual edges |
| What a page is given, in a loaded world | about 190 MB, 28 MB compressed |
| From opening the page to playing, 50 Mbps and 100 ms ping | 4.4 s |
| Another tab taking over, locally | 0.7 s |
| What the daemon keeps, at most in the recording | 176 MB of buffers, 44 MB of draws |

## Known gaps

- Not measured on the target Xeon, nor over a real network.
- "Improved transparency" and debug-point shaders do not translate yet. Screenshots and world icons made by the game are blank.
- Mods tried so far, in the real game: Fabric API, Mod Menu and Sodium 0.9.4 work. Everything else is untested.
- A mod can read the key to the account tokens, because the game runs as the same user as the daemon. Install only mods you trust.
- Microsoft sign-in has only been tested against a stand-in server, passkeys only with recorded and simulated devices.
- The longest unattended run so far was 22 minutes; the 24-hour one is still to be done.
- Only one Chromium browser on an NVIDIA GPU has been tried.
