# Build Web Launcher

You are building the real product from a working prototype. The repository is `/home/kelvin/Code/Web/web-launcher`. Read `README.md` and all the code first (about 3,300 lines): the prototype answers most questions about how the game behaves.

Work through the milestones below in order. Finish and verify each one before starting the next, and report after each.

## The product

Web Launcher is for people who have a VPS. It runs the real Minecraft: Java Edition client on the VPS and lets the owner play it from a browser. The game's logic runs on the server. Drawing happens on the user's own PC, because VPS CPUs are often old Xeons that are far too slow for software rendering.

What the user asked for:

- A Minecraft launcher in the browser, with the game running on the VPS.
- Vanilla and Fabric, with the same mod compatibility as a normal launcher, as far as that is possible.
- Efficient and smooth on old Xeon CPUs, with rendering on the user's PC.
- One running game at a time. No parallel instances.
- The game keeps running when the browser closes, so it can be used for AFK.
- A great user experience.
- Microsoft accounts, and offline accounts with a custom name.
- Two-factor login (a password, plus a passkey or a 2FA code) before a browser may see or control the game.
- A web page to manage mods: upload your own jars, and search and install from Modrinth. This is a must-have.

### Scope the user has decided

- **Minecraft 26.3 only.** Do not add 26.4 or older versions.
- **Fabric only.** Vanilla runs on Fabric Loader with only our mod. Do not add Quilt or NeoForge.

Keep version-specific code inside the mod, so that a second version could be added later. Build nothing else for that.

## What the prototype proved

Measured on a Ryzen 5 9600X limited to one core (two threads), at 1920x1080, 12 chunks and 60 fps, with a 1 GB heap and a 2 GB memory cap:

| Scene | Mbps | Render thread, ms p50 / p95 |
|---|---|---|
| Standing still | 3.6 | 2.3 / 3.8 |
| Village | 9.3 | 2.1 / 3.2 |
| 100 mobs | 19.0 | 2.8 / 4.1 |
| Flying 33 blocks/s | 20.5 | 2.1 / 3.5 |
| Spinning, new terrain appearing | 26.1 | 2.1 / 3.6 |

- The unmodified 26.3 client runs with no GPU, display or sound device.
- WebGPU draws every tested scene correctly, with no validation errors.
- With 100 ms of simulated ping, the view follows the mouse in 14 ms, against 118 ms through the game.

### What is not proven

- **Nothing has run on a Xeon or over a real network.** Delay was simulated on one machine, without packet loss or limited bandwidth.
- No mod other than ours has been tested, including Sodium.
- Mouse look was measured with synthetic input. The user has played it for about 20 seconds and has not said how it felt.
- The browser side ran in one Chromium browser on an NVIDIA GPU. Firefox, Safari and other GPUs are untested.
- Login, multiplayer, sound and reconnecting do not exist.

## How the prototype works

The daemon has replaced `relay/` and `shaders/` since. They are in the first commit, 4350d01.

```
Minecraft JVM + mod/  --Unix socket-->  relay/ (Node)  --HTTP, zstd-->  web/ (WebGPU)
                      <--------------                  <--WebSocket input--
```

**Mod (`mod/`, Java 25, Fabric mixins).** Minecraft 26.3 renders through `com.mojang.renderpearl`, which has replaceable backends. `PreferredGraphicsApiMixin` makes `RemoteBackend` the only one. The game's window uses SDL's `dummy` video driver and OpenAL uses its `null` driver, both set by environment variables.

- `Storage` keeps a server-side copy of every buffer and sends bytes only when a draw reads them. Staging copies therefore never reach the network. Keep this.
- `RemoteRenderPass` turns indirect and multi-draws into plain draws, so the browser needs no indirect-draw features.
- `Input` applies browser input just before the game turns the player. Each frame's `CAMERA` record says which mouse movement that frame already includes.
- `CameraMixin` culls against a wider view, so turning locally does not uncover empty space.

**Stream.** Records of `{u32 op, u32 bytes, payload}`, little-endian and padded to 4 bytes, in length-prefixed chunks that never split a record. Opcodes are in `Op.java` and `protocol.mjs`.

**Relay (`relay/`, Node).** Translates shaders, applies the moving-mesh codec, and sends one endless zstd HTTP response, which browsers decompress natively. The zstd window log must stay at 23 or below, the most browsers accept. Its long window also acts as the delta coding between frames. At most a few frames are unacknowledged at a time, which paces the game to the link.

**Codec (`web/rigid.js`).** Entities and items are rebuilt on the CPU every frame, but their shapes only move. A run of vertices is sent as a reference to last frame's run plus twelve 16-bit matrix values. Encoder and decoder repeat identical arithmetic on the decoder's own output, so errors cannot accumulate. This cut 100 mobs from 92.5 to 19.0 Mbps, with a worst error of 0.22 pixels at 1080p.

**Shaders (`shaders/`, Rust with `naga`).** Rewrites SPIR-V before translating it to WGSL: splits combined samplers, and turns texel buffers into textures and push constants into a uniform.

**Page (`web/`).** The game renders with row 0 at the bottom, as OpenGL does, so vertex shaders flip Y, front faces wind clockwise, and the final copy to the canvas flips the picture. For local mouse look the page redraws the last frame, multiplying a rotation into the world's projection only. The hand and interface have separate projection buffers and stay still.

## Lessons that cost time

1. **Never guess what a buffer holds.** The codec once treated any large vertex buffer as mob vertices. It corrupted integer chunk positions, which look like near-zero floats, and left holes in the terrain. The check had the same blind spot, so it passed. The codec now encodes only the ranges that the frame's own draws read in the entity layout. Everything else must match bit for bit.
2. **Buffers mix vertex formats.** One buffer holds entities, particles, shadows and lines. Naming a buffer after the first pipeline that uses it gives wrong conclusions.
3. **`requestAnimationFrame` stops for hidden or covered pages.** The game waits for acknowledgements, so the page needs a timer as a fallback or everything freezes.
4. **The game creates pipelines and fills buffers in the middle of a render pass.** WebGPU uploads run before the submitted commands, so overwriting data already used in the same submit needs a split.
5. **Resources destroyed in a frame are still needed to redraw that frame** for local mouse look. Destroy them when the next frame arrives.
6. **Look at the picture.** Counters showed no errors while terrain was missing.

## Target architecture

These are recommendations from building the prototype, not user decisions. If you find a better option, say why before changing course.

- **One Rust daemon** replaces the Node relay and the shader tool. It serves the page, runs the launcher, supervises the game, holds the session state, and runs the codec on its own thread. Rust fits because `naga` is a Rust library and the result can be a single binary.
- **The daemon outlives both the browser and the game**, like `tmux`. A browser disconnecting must be invisible to the game. The prototype instead drops the game's connection, so this must be redesigned.
- **TypeScript for the page.** Keep the renderer and codec free of any UI framework.
- **Port the codec without changing its arithmetic.** Test that the Rust encoder and the browser decoder agree bit for bit on recorded sessions. JavaScript's `Math.round` rounds halves towards positive infinity, unlike Rust's `round`, and `Math.cbrt` and `Math.hypot` may not match Rust's versions exactly. Replace such functions on both sides with arithmetic that is exactly specified.

## Milestones

### 1. Native daemon, same features

Replace the relay and shader tool with the daemon, using the existing page and mod.

Done when:
- Recorded sessions look the same as through the Node relay, and codec verification passes.
- Bandwidth is no worse than the table above.
- Encoding 100 mobs takes 2 ms or less per frame at the median on the development machine. It is about 4 ms in JavaScript.
- `scripts/` has a way to copy a self-contained test build to a VPS and run the benchmark there. The prototype reads game files from the local Prism Launcher folder, which a VPS does not have.

**Then stop and ask the user to run it on their VPS**, and to give you the CPU model, RAM and ping. The targets are 60 fps, with 30 fps as the minimum, and about 20 Mbps or less in normal play. If 30 fps is out of reach, discuss it before continuing.

### 2. Close the browser, come back later

This is the feature that makes the product useful for AFK, and the largest technical risk left.

The daemon must hold everything a new browser needs: buffers, CPU-uploaded textures, views, samplers and pipelines. In the benchmark session, buffers were filled to about 187 MB. Set a memory budget and report real use.

**The hard part is textures that only ever exist on the browser's GPU.** The game draws all of its block, item and GUI texture atlases with render passes. In a recorded session the CPU never uploaded to any of the 13 atlases:

- 9 were drawn once, during loading, and never again.
- 3 were redrawn regularly for animated sprites.
- 1, the interface's item atlas, was drawn only when new items appeared.

The lightmap is also drawn on the GPU, but often, so it recovers by itself.

A browser that joins later would show blank textures. Suggested approach: for each persistent render target, the daemon keeps the passes that produced its current contents, along with the resources they read, even after the game destroys those. A full clear or full overwrite empties that list. Animated sprites need compaction, or the list grows forever. If this proves too fragile, the fallback is to trigger the game's own resource reload when a browser attaches, which costs a pause of some seconds.

It must also work when **no browser is connected while the game loads**.

While detached:
- Ticks stay at full speed and frames drop to a low rate. Keep the state current without queueing frames.
- All keys and buttons are released, unless the user chose to keep holding attack or use.
- A singleplayer world does not pause.

Done when:
- Reloading the page at any moment, including during loading, restores a picture that matches one from an uninterrupted browser.
- Time from opening the page to playing is measured and reported, on a simulated 50 Mbps link.
- A second browser takes over cleanly, and the first one says so.
- The game survives a 24-hour detached run with flat memory use, and reattaching works afterwards.
- Killing the page, the connection or the browser never disturbs the game.

### 3. Launcher

- **First run:** set an owner password and a second factor (a passkey, or an authenticator app's codes), show one-time recovery codes, then sign in with Microsoft. Allow several passkeys, and removing them.
- **Install:** fetch 26.3, its libraries and assets, the Java runtime the version file asks for, and Fabric Loader. Verify every hash. Resume interrupted downloads and show honest progress. Use Mojang's and Fabric's official metadata.
- **Microsoft sign-in:** device-code flow. Tokens are encrypted at rest and never logged. **It needs a client ID that Mojang has approved. The project ships none and never borrows another launcher's:** whoever runs it sets their own in the interface, or a group presets it with `--microsoft-client-id` or `WEB_LAUNCHER_MICROSOFT_CLIENT_ID`. People who are given a launcher that is set up must not have to know about registrations; the guide to them stays folded away. New applications get a 403 from `api.minecraftservices.com` until approved. Until then, test only with local singleplayer worlds.
- **Offline accounts:** profiles with a name the user chooses, for singleplayer and for servers that do not check accounts. They unlock once a Microsoft account that owns the game has signed in, as in Prism Launcher, so they never replace owning it. Use the standard offline UUID (the version 3 UUID of `OfflinePlayer:<name>`), and check names against Minecraft's rules. The page lists all accounts, switches between them and removes them.
- **Mods (required):** search and install from Modrinth, filtered to 26.3 and Fabric, with dependencies resolved. Also allow uploading a jar. Show, enable, disable, update and remove mods.
- **Settings:** memory, view distance, frame limit and JVM arguments, with defaults based on the machine.
- **Play and stop**, a readable log, and a clear explanation when the game crashes.

Done when a clean Linux machine goes from nothing to playing, using only the web page after installation.

### 4. Complete the playing experience

- **Sound.** The game plays through `com.mojang.blaze3d.audio` (`Channel`, `SoundBuffer`, `Listener`). Send sound data once, then small play, stop, move and volume events, and play them with Web Audio. Streamed music arrives through `Channel.attachBufferStream`. The game polls for finished sounds, so playback state must stay right with no browser connected.
- **Screen size:** follow the browser window. The prototype is fixed at 1920x1080. Choose a sensible size for detached play and high-DPI screens.
- **Input:** clipboard both ways, non-US keyboard layouts, text composition for languages such as Chinese and Japanese, scrolling, extra mouse buttons, and fullscreen that captures Escape and Ctrl+W where the browser allows it.
- **Local mouse look:** keep it correct while riding, sleeping, in third person, with a spyglass and with smooth camera. Turn it off where it would be wrong.
- **Slow links:** lower the frame rate smoothly rather than building up delay. Test with limited bandwidth and packet loss, not only added delay.
- **Screenshots:** `copyTextureToBuffer` currently returns zeroes. Fetch the pixels from the browser when one is connected, and do something sensible when none is.
- **"Improved transparency":** its shaders do not translate yet because fragment outputs are arrays. Support it or hide the option.
- **Unsupported browser:** say what is missing and what to use instead.

Done when the user can play normally for an hour without meeting a missing basic feature.

### 5. Mods and AFK

- Test popular Fabric mods: Fabric API, Sodium, Lithium, a minimap, a HUD mod and an inventory mod. Then test Iris without shader packs, and with one. Publish a compatibility table from real tests.
- Mods that call OpenGL or Vulkan directly, or embed a browser, cannot work. Detect them where possible and warn before launch instead of crashing.
- AFK page: status, health, position, chat and the reason for a disconnect, light enough for a phone and without WebGPU. Auto-reconnect is optional and off by default, because some servers forbid AFK play.

### 6. Release

- One install command, a systemd service, updates that keep worlds and settings, and a clean uninstall.
- **HTTPS is required**, because browsers offer WebGPU only on secure pages. Support a domain with an automatic certificate, running behind an existing reverse proxy, and an SSH tunnel. Proxies may buffer or recompress the stream, so test this and document the settings.
- Documentation for an ordinary VPS owner.

## Security

This page controls someone's Minecraft account and runs code on their server.

- Listen on localhost by default. Refuse public access until an owner password and a second factor are set.
- Login takes two factors: the password, then a passkey (WebAuthn) or a TOTP code. A session that has passed only the first can do nothing else. Refuse a TOTP code that was already used. Passkeys belong to one domain name, so a user who reaches the page through different addresses needs a code as well. Losing the second factor is recovered with a recovery code, or with a command on the server itself.
- Require the full login on every endpoint, including the stream and the WebSocket. Rate-limit attempts at both steps. Use secure, HTTP-only, same-site cookies.
- Check the `Origin` header on the WebSocket and on every request that changes something, as the prototype does for its WebSocket.
- Run the game as an unprivileged user with a memory limit. Treat mods as untrusted code that must not reach the account tokens beyond what the game itself is given.
- **Open:** the game now runs as the daemon's user, so a hostile mod can read `config/`, where the key to the account tokens is. The installer (milestone 6) must create a second system user for the game. Until then, only trusted mods should be installed together with a Microsoft account.
- Validate file names from uploads and mod metadata against path traversal.
- Limit the size of every message from the browser.

## Legal

- Never put Minecraft code, assets, or decompiled sources in the repository or in a release. Download them from Mojang on the user's machine.
- [mcweb](https://github.com/dbefer123/mcweb), a similar project, showed no licence when checked. Do not copy its code. [webcraft](https://github.com/chiikabu/webcraft) is Apache-2.0.
- The product must not look official.

## Working on this machine

- **Limit RAM.** An earlier run probably crashed this PC. Run every JVM with an explicit `-Xmx`, inside `systemd-run --user --scope -p MemoryMax=2G -p MemorySwapMax=0`, one at a time. `/tmp` is held in RAM, so keep large files out of it.
- **Do not use Gradle's shared cache while the user's own Gradle daemon holds its lock**, and do not kill that daemon. `scripts/game.mjs` builds the mod in about a second with plain `javac`, because 26.3 is not obfuscated.
- **Browser:** follow the user's global `CLAUDE.md`. If the browser it names is not connected, ask before using another.
- `grep` in the shell may be a wrapper that skips binary files. Use `/usr/bin/grep` on class files.
- **Commit, push or publish only when asked.** The folder is not a Git repository yet, so ask before creating one.
- Partial 26.3 sources for reference are in `~/.cache/web-launcher-ref/26.3`. The full source jar is `~/Code/Java/open-crafter/.gradle/loom-cache/minecraftMaven/net/minecraft/minecraft-merged-7a85c54fc6/26.3/minecraft-merged-7a85c54fc6-26.3-sources.jar`. Read only: that folder belongs to another project.
- `captures/final.zst` is a recorded 70-second session. Use it to test the daemon, codec and page without starting the game.

## How to verify

- Test the real thing: start the game, open the page, look at the picture and use it.
- Compare images where exactness matters, such as reconnecting and local mouse look.
- Keep recorded sessions as regression tests. Update them when the stream format changes.
- Rerun the benchmark after changes to the renderer, codec or culling, and compare it with the table above.
- Simulate at least 100 ms of ping during normal testing.
- Say plainly what you did not test. Do not present an estimate as a measurement.

## Ask the user

Ask when you reach the point where the answer matters, not all at once:

1. The VPS's CPU model, RAM, traffic limit and ping (end of milestone 1).
2. The approved Microsoft client ID (milestone 3). Approval is manual and can take time, so remind them at the start.
3. Whether Iris shader packs are essential (before milestone 5).
4. The licence and public name (before release).

Start by reading the prototype. Then give a short plan for milestone 1 and begin.
