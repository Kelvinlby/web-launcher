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
To deploy without a client ID and allow only offline accounts, start with `--offline-only` or `WEB_LAUNCHER_OFFLINE_ONLY=1`
(or `scripts/vps.sh launcher user@host OFFLINE_ONLY=1`).
For development without one, `--test-account` adds an account for singleplayer.

On a server, over an SSH tunnel (quick try-out):

    scripts/vps.sh launcher user@host
    scripts/vps.sh bench user@host      # is the CPU fast enough?

## Deploying on a VPS (Tailscale HTTPS)

This section is written as a step-by-step runbook for humans and coding agents deploying Web Launcher permanently on a Linux x86-64 VPS with Tailscale-only HTTPS and tuned WAN streaming.

### 0. Gather inputs and check the VPS

Confirm with the user (or inspect the target host) before changing the server:

1. **Account mode:** standard Microsoft sign-in (optional `--microsoft-client-id ID`) or **offline-only** (`--offline-only`, requires no client ID, allows only offline accounts).
2. **Tailscale HTTPS address** (discover `<tailnet>` from `tailscale status --json` -> `MagicDNSSuffix`, and `<machine>` from `Self.DNSName`):
   - **Dedicated subdomain (Tailscale Service):** `https://<name>.<tailnet>.ts.net` (e.g. `https://mc.<tailnet>.ts.net`) via `tailscale serve --service=svc:<name>`. Requires tagging the VPS node and approving `svc:<name>` in the Tailscale Admin Console.
   - **Machine hostname (simplest, no Admin Console changes):** `https://<machine>.<tailnet>.ts.net` via `tailscale serve --bg --https=443 http://127.0.0.1:8770`.
   - Note: Tailscale MagicDNS only supports single-label names under `<tailnet>.ts.net`; sub-subdomains like `mc.<machine>.<tailnet>.ts.net` are not resolved or issued certificates by Tailscale.
3. **Prerequisites on the VPS:** Linux x86-64, systemd, Tailscale installed and connected to the tailnet with **HTTPS Certificates** enabled in the Tailscale Admin Console (`DNS -> HTTPS Certificates`), and `sudo` access. Inspect RAM (`free -h`) to size `MemoryMax` (leave at least 1.5–2 GiB free for the OS and other services).

### 1. Build and upload the static binary

Build a self-contained musl binary on the build machine (needs `rustup target add x86_64-unknown-linux-musl` and `gcc`) and transfer it compressed:

```sh
scripts/build.sh musl
gzip -1 -c daemon/target/x86_64-unknown-linux-musl/release/weblauncher \
  | ssh user@host 'gunzip > /tmp/weblauncher.new && chmod 755 /tmp/weblauncher.new'
```

### 2. Install under a dedicated system user in `/opt/weblauncher`

Do **not** run Web Launcher as `root` or as a personal login user — the daemon spawns Minecraft and user-installed Fabric mods. On the VPS (with `sudo`):

```sh
# 1. Create dedicated unprivileged system user
id -u weblauncher >/dev/null 2>&1 || \
  sudo useradd --system --no-create-home --home-dir /opt/weblauncher --shell /usr/sbin/nologin weblauncher

# 2. Install binary (read-only to the service) and private data directory
sudo install -d -m 755 -o root -g root /opt/weblauncher
sudo install -d -m 700 -o weblauncher -g weblauncher /opt/weblauncher/data
sudo install -m 755 -o root -g root /tmp/weblauncher.new /opt/weblauncher/weblauncher
rm -f /tmp/weblauncher.new
```

Create `/etc/systemd/system/weblauncher.service`. Replace `<FQDN>` with the exact Tailscale hostname (e.g. `mc.example.ts.net`), adjust `MemoryMax` for the VPS's RAM, and add `--offline-only` (or `--microsoft-client-id <ID>`) to `ExecStart` as requested:

```ini
[Unit]
Description=Web Launcher
After=network-online.target tailscaled.service
Wants=network-online.target

[Service]
Type=simple
User=weblauncher
Group=weblauncher
WorkingDirectory=/opt/weblauncher
ExecStart=/opt/weblauncher/weblauncher serve --port 8770 --data /opt/weblauncher/data --host <FQDN> --offline-only
Restart=on-failure
RestartSec=3
TimeoutStopSec=45
LimitNOFILE=65536
Environment=HOME=/opt/weblauncher/data

NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/opt/weblauncher/data
MemoryMax=6G
MemorySwapMax=0

[Install]
WantedBy=multi-user.target
```

Important flags and invariants:
- `weblauncher` always binds strictly to `127.0.0.1:<port>`. **Never** expose port `8770` publicly.
- `--host <FQDN>` (or `WEB_LAUNCHER_HOST=<FQDN>`) is **required** when accessing via a hostname other than `localhost`; without it, non-localhost `Host` headers return `403`. `weblauncher` also handles `X-Forwarded-Host` matching `--host` so `Origin`, `Secure` cookies, WebAuthn passkeys, and `/up` WebSockets work behind Tailscale Serve or reverse proxies.
- `TimeoutStopSec=45` gives Minecraft its full 30-second graceful save window on stop/restart.

Enable and start the service:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now weblauncher.service
```

### 3. Tune the VPS network stack for WAN streaming

Web Launcher streams 3–26 Mbps of zstd-compressed WebGPU commands over HTTP (`/stream`) with low-latency WebSocket input (`/up`). Default Linux `cubic` + 208 KB socket buffers bottleneck high-RTT links. On the VPS:

```sh
sudo modprobe tcp_bbr
printf 'tcp_bbr\n' | sudo tee /etc/modules-load.d/tcp_bbr.conf >/dev/null
sudo tee /etc/sysctl.d/99-weblauncher-net.conf >/dev/null <<'EOF'
net.core.default_qdisc = fq
net.ipv4.tcp_congestion_control = bbr
net.core.rmem_max = 16777216
net.core.wmem_max = 16777216
net.core.rmem_default = 262144
net.core.wmem_default = 262144
net.ipv4.tcp_rmem = 4096 131072 16777216
net.ipv4.tcp_wmem = 4096 131072 16777216
net.ipv4.tcp_slow_start_after_idle = 0
net.ipv4.tcp_notsent_lowat = 131072
net.ipv4.tcp_mtu_probing = 1
net.ipv4.tcp_fastopen = 3
net.core.netdev_max_backlog = 4096
EOF
sudo sysctl --system
```

If UFW (or another host firewall) is active, allow Tailscale's WireGuard port so peers can form direct UDP tunnels instead of falling back to DERP TCP relays (do **not** open `8770`):

```sh
sudo ufw allow 41641/udp comment "Tailscale WireGuard direct"
```

### 4. Expose over Tailscale-only HTTPS

Tailscale Serve runs in kernel-TUN `tailscaled`, provisions trusted Let's Encrypt certificates automatically, enables HTTP/2 multiplexing, passes `/stream` (`Content-Encoding: zstd`) without re-compression or buffering, and stays private to the tailnet.

- **Option A — Dedicated subdomain `https://<name>.<tailnet>.ts.net` (Tailscale Service):**
  1. In **Tailscale Admin Console -> Access Controls**, ensure a server tag exists in `tagOwners` (e.g. `"tag:server": ["autogroup:admin"]`).
  2. In **Machines**, edit ACL tags on the VPS and assign `tag:server`. *(Note: tagging converts a user-owned machine into a tagged node; if you use Tailscale SSH with `dst: ["autogroup:self"]`, add `"tag:server"` to `dst`.)*
  3. On the VPS, advertise the service:
     ```sh
     sudo tailscale serve --service=svc:<name> --https=443 --yes http://127.0.0.1:8770
     ```
  4. In **Services -> `svc:<name>` -> Hosts**, approve the VPS (or pre-authorize it via `autoApprovers.services` in Access Controls).

- **Option B — Machine hostname `https://<machine>.<tailnet>.ts.net`:**
  ```sh
  sudo tailscale serve --bg --https=443 http://127.0.0.1:8770
  ```

*(Optional: run `sudo tailscale set --operator=$USER` so future `tailscale serve` commands do not need `sudo`.)*

### 5. Verify and hand off the setup link

Run these checks to confirm the deployment is healthy and strictly Tailscale-only:

```sh
# On the VPS:
systemctl is-active weblauncher.service                                                       # expect: active
curl -sS -o /dev/null -w "%{http_code}\n" -H "Host: <FQDN>" http://127.0.0.1:8770/api/auth/state      # expect: 200
curl -sS -o /dev/null -w "%{http_code}\n" -H "Host: evil.example" http://127.0.0.1:8770/api/auth/state # expect: 403
tailscale serve status                                                                        # expect: https://<FQDN> (tailnet only)
# First HTTPS request triggers ACME cert issuance (may take 10–30 s once):
curl -sS -i --max-time 35 https://<FQDN>/api/auth/state                                       # expect: HTTP/2 200

# Print the one-time owner login setup URL for the user:
sudo journalctl -u weblauncher.service -n 20 --no-pager | grep "Set up your login"
```

Also verify from another machine that `http://<VPS_PUBLIC_IP>:8770` is refused/unreachable, and check `tailscale ping <VPS>` (a `direct` path gives the lowest latency; if `tailscale netcheck` on the VPS shows `UDP: false`, the provider blocks UDP and Tailscale will use the nearest DERP relay).

### Upgrading later

```sh
scripts/build.sh musl
gzip -1 -c daemon/target/x86_64-unknown-linux-musl/release/weblauncher \
  | ssh user@host 'gunzip > /tmp/weblauncher.new && chmod 755 /tmp/weblauncher.new'
ssh -t user@host 'sudo install -m 755 -o root -g root /tmp/weblauncher.new /opt/weblauncher/weblauncher && rm -f /tmp/weblauncher.new && sudo systemctl restart weblauncher.service'
```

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
