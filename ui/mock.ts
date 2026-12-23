// The whole of docs/API.md in memory, for working on the interface without a game or a daemon.
//
//   npm run build && npm run mock -- [--port 8801] [--scenario ready] [--slow 250]
//
// Open /__mock to choose a scenario. Password: "correct horse". Code: 123456. Setup code: K7QF-2MXD.
// Worth trying: accounts and mods whose name contains "fail", which the server refuses.

import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { readFile } from "node:fs/promises";
import { parseArgs } from "node:util";
import type { Account, AuthState, Hit, Line, Mod, Plan, Project, Security, Status, Values } from "./src/types.ts";

const { values: args } = parseArgs({ options: { port: { type: "string", default: "8801" }, scenario: { type: "string", default: "ready" }, slow: { type: "string", default: "250" } } });
const GB = 1024 ** 3;
const MB = 1024 ** 2;
const minute = 60_000;
const day = 1440 * minute;
const now = () => Date.now();
const uuid = () => crypto.randomUUID();

const scenarios = {
  fresh: "Nothing set up: first run, nothing installed",
  login: "Set up, but signed out",
  missing: "Signed in, game not installed, no accounts",
  installing: "Installation half done",
  installfailed: "Installation stopped by an error",
  noclientid: "Installed, no Microsoft client ID, no accounts",
  offlineonly: "Installed, offline-only mode, no accounts",
  empty: "Installed, account chosen, no mods",
  ready: "Ready to play, with mods, updates and problems",
  running: "The game is running and nobody watches",
  restart: "The game is running and mods changed",
  crashed: "The game crashed because of a mod",
} as const;
type Scenario = keyof typeof scenarios;

const defaults: Values = { heapMb: 2048, viewDistance: 10, simulationDistance: 8, fpsLimit: 60, width: 1920, height: 1080, javaArgs: "", microsoftClientId: "" };
const limits = { heapMb: [1024, 6144], viewDistance: [2, 32], simulationDistance: [5, 32], fpsLimit: [10, 260], width: [640, 3840], height: [360, 2160] };
const clientId = "5b1d7c2e-9a44-4f0e-8c1b-2f6e0d3a7b95";

type Entry = { slug: string; title: string; author: string; description: string; downloads: number; categories: string[]; size: number; version: string; needs?: string[]; conflict?: string };
const catalog: Entry[] = [
  { slug: "fabric-api", title: "Fabric API", author: "modmuss50", description: "The common base that most Fabric mods are built on.", downloads: 148_300_000, categories: ["library"], size: 2.4 * MB, version: "0.152.1+26.3" },
  { slug: "sodium", title: "Sodium", author: "jellysquid3", description: "A much faster renderer for the game, with fewer stutters and higher frame rates.", downloads: 121_900_000, categories: ["optimization"], size: 1.3 * MB, version: "0.9.2+mc26.3" },
  { slug: "lithium", title: "Lithium", author: "2No2Name", description: "Speeds up game physics, mobs and ticking without changing how anything behaves.", downloads: 74_200_000, categories: ["optimization"], size: 780 * 1024, version: "0.21.0+mc26.3" },
  { slug: "iris", title: "Iris Shaders", author: "coderbot", description: "Loads shader packs and works together with Sodium.", downloads: 103_500_000, categories: ["decoration", "optimization"], size: 2.9 * MB, version: "1.11.3+26.3", needs: ["sodium"], conflict: "Shader packs draw with OpenGL directly, which Web Launcher cannot show." },
  { slug: "modmenu", title: "Mod Menu", author: "Prospector", description: "Adds a screen to the game that lists your mods and opens their settings.", downloads: 96_100_000, categories: ["utility"], size: 940 * 1024, version: "18.0.0", needs: ["fabric-api", "placeholder-api"] },
  { slug: "placeholder-api", title: "Text Placeholder API", author: "Patbox", description: "A small library for text with placeholders.", downloads: 31_400_000, categories: ["library"], size: 210 * 1024, version: "3.1.0+26.3" },
  { slug: "appleskin", title: "AppleSkin", author: "squeek502", description: "Shows how much hunger and saturation food gives before you eat it.", downloads: 58_800_000, categories: ["food", "utility"], size: 92 * 1024, version: "3.0.8+mc26.3", needs: ["fabric-api"] },
  { slug: "xaeros-minimap", title: "Xaero's Minimap", author: "xaero96", description: "A minimap in the corner of the screen, with waypoints, cave maps and dots for mobs and players nearby.", downloads: 88_600_000, categories: ["utility", "adventure", "transportation"], size: 1.6 * MB, version: "25.4.1", needs: ["fabric-api"] },
  { slug: "jei", title: "Just Enough Items", author: "mezz", description: "Look up any item, how to craft it and what it is used for.", downloads: 67_700_000, categories: ["utility", "management"], size: 1.5 * MB, version: "27.2.0.14" },
  { slug: "inventory-profiles-next", title: "Inventory Profiles Next", author: "blackd", description: "Sorts chests and your inventory with one key and refills your hand when a stack runs out.", downloads: 39_300_000, categories: ["management", "storage", "utility"], size: 3.2 * MB, version: "2.3.0", needs: ["fabric-api", "fabric-language-kotlin"] },
  { slug: "fabric-language-kotlin", title: "Fabric Language Kotlin", author: "modmuss50", description: "Lets mods be written in Kotlin.", downloads: 61_000_000, categories: ["library"], size: 7.8 * MB, version: "1.14.6+kotlin.2.4.0" },
  { slug: "wall-jump-fail", title: "Wall Jump (fails)", author: "mocktester", description: "The server refuses to install this one, to see how that looks.", downloads: 12_400, categories: ["game-mechanics"], size: 60 * 1024, version: "1.0.0" },
  { slug: "falling-leaves", title: "Falling Leaves", author: "RandomMcSomethin", description: "Leaves drift down from trees.", downloads: 22_900_000, categories: ["decoration"], size: 350 * 1024, version: "1.19.0", needs: ["fabric-api"] },
  { slug: "waystones", title: "Waystones", author: "BlayTheNinth", description: "Stones you can teleport between once you have found them.", downloads: 45_100_000, categories: ["transportation", "adventure", "worldgen"], size: 1.1 * MB, version: "26.3.4", needs: ["balm"] },
  { slug: "balm", title: "Balm", author: "BlayTheNinth", description: "A library for mods by the same author.", downloads: 47_300_000, categories: ["library"], size: 890 * 1024, version: "26.3.2" },
  { slug: "terralith", title: "Terralith", author: "Starmute", description: "Nearly a hundred new places to find, made from the game's own blocks.", downloads: 36_800_000, categories: ["worldgen", "adventure"], size: 2.2 * MB, version: "2.7.1" },
  { slug: "simple-voice-chat", title: "Simple Voice Chat", author: "henkelmax", description: "Talk to players near you.", downloads: 52_600_000, categories: ["social", "utility"], size: 5.6 * MB, version: "26.3-2.7.4", needs: ["fabric-api"] },
  { slug: "zoomify", title: "Zoomify", author: "isXander", description: "Zoom with a key, as smooth and as far as you like.", downloads: 28_500_000, categories: ["utility"], size: 610 * 1024, version: "2.16.0", needs: ["fabric-language-kotlin"] },
];
for (let i = 1; i <= 26; i++) catalog.push({ slug: `tweak-${i}`, title: `Small Tweak ${i}`, author: "mocktester", description: "One of many small mods, here to fill the second and third page of the list.", downloads: 900_000 - i * 31_000, categories: ["utility", "cursed"], size: (40 + i) * 1024, version: `1.${i}.0` });

const project = (e: Entry) => `P${[...e.slug].map((c) => c.charCodeAt(0).toString(36)).join("").slice(0, 7)}${catalog.indexOf(e)}`;
const iconOf = (e: Entry) => (e.slug.startsWith("tweak") ? null : `/api/modrinth/icon?url=${encodeURIComponent(`https://cdn.modrinth.com/data/${project(e)}/icon.png`)}`);
const modOf = (e: Entry): Mod => ({
  file: `${e.slug}-${e.version}.jar`, id: e.slug, name: e.title, version: e.version, description: e.description, authors: [e.author], enabled: true,
  icon: `/api/mods/${encodeURIComponent(`${e.slug}-${e.version}.jar`)}/icon`, source: { project: project(e), slug: e.slug, versionId: `${project(e)}-0` }, update: null, problem: null,
});
const pick = (slug: string) => catalog.find((e) => e.slug === slug)!;

function manyMods(): Mod[] {
  const list = ["fabric-api", "sodium", "lithium", "modmenu", "appleskin", "xaeros-minimap", "zoomify"].map((s) => modOf(pick(s)));
  const of = (id: string) => list.find((m) => m.id === id)!;
  Object.assign(of("sodium"), { version: "0.9.1+mc26.3", source: { ...of("sodium").source!, versionId: `${project(pick("sodium"))}-1` }, update: { versionId: `${project(pick("sodium"))}-0`, version: "0.9.2+mc26.3" } });
  Object.assign(of("xaeros-minimap"), { update: { versionId: "x", version: "25.5.0" } });
  of("zoomify").problem = "Needs Fabric Language Kotlin 1.13 or newer";
  of("appleskin").enabled = false;
  list.push({ file: "home-brew-hud-0.3.jar", id: "home_brew_hud", name: "Home Brew HUD", version: "0.3", description: "", authors: ["Mara"], enabled: true, icon: null, source: null, update: null, problem: null });
  return list;
}

const microsoft: Account = { id: "a1", name: "RiverOtter", uuid: uuid(), kind: "microsoft", selected: true, problem: null };
const crash = {
  title: "Xaero's Minimap stopped the game",
  advice: "It failed while drawing the map. Turn it off to play without it, or see whether there is an update.",
  mod: "xaeros-minimap",
  report: `---- Minecraft Crash Report ----
// Mock: written for this page, not by the game.

Time: 2026-12-22 13:41:07
Description: Rendering overlay

java.lang.IllegalStateException: Texture view was closed while in use
	at xaero.hud.minimap.render.MapRenderer.draw(MapRenderer.java:412)
	at xaero.hud.minimap.Minimap.render(Minimap.java:188)
	at net.minecraft.client.gui.Gui.render(Gui.java:301)
	at net.minecraft.client.Minecraft.runTick(Minecraft.java:1204)

-- System Details --
Minecraft Version: 26.3
Memory: 912 MiB / 2048 MiB
Is Modded: Definitely; fabric`,
};

function fresh(scenario: Scenario) {
  const installed = !["fresh", "login", "missing", "installing", "installfailed"].includes(scenario);
  const alive = scenario === "running" || scenario === "restart";
  const offlineOnly = scenario === "offlineonly";
  const hasAccount = installed && scenario !== "noclientid" && !offlineOnly;
  const status: Omit<Status, "account"> = {
    version: "26.3", loader: "0.20.1",
    install: { state: installed ? "ready" : "missing", updating: false, step: null, doneBytes: 0, totalBytes: 0, error: null },
    update: { waiting: scenario === "running", checked: installed ? Date.now() - 12 * 60_000 : null, error: null },
    game: { state: alive ? "running" : scenario === "crashed" ? "crashed" : "stopped", since: now() - 134 * minute, memoryBytes: alive ? 1.62 * GB : 0, watched: false, crash: scenario === "crashed" ? crash : null },
    offlineOnly,
    restartNeeded: scenario === "restart",
    machine: { cpu: "Intel Xeon E5-2680 v4", cores: 4, memoryBytes: 7.8 * GB },
  };
  if (scenario === "installing") status.install = { state: "running", updating: false, step: "Downloading assets", doneBytes: 402 * MB, totalBytes: 871 * MB, error: null };
  if (scenario === "installfailed") status.install = { state: "failed", updating: false, step: null, doneBytes: 402 * MB, totalBytes: 871 * MB, error: "The connection to resources.download.minecraft.net was lost. Check the server's network, then continue." };
  const auth: AuthState = { setup: scenario === "fresh", step: scenario === "fresh" ? "setup" : scenario === "login" ? "password" : "done", methods: ["totp"] };
  const security: Security = {
    passkeys: [{ id: "k1", name: "Laptop fingerprint", created: now() - 40 * day, lastUsed: now() - 3 * 60 * minute }],
    recoveryCodesLeft: 9,
    sessions: [
      { id: "s1", created: now() - 3 * 60 * minute, lastUsed: now(), browser: "Firefox on Linux", current: true },
      { id: "s2", created: now() - 12 * day, lastUsed: now() - 26 * 60 * minute, browser: "Chrome on Android", current: false },
    ],
  };
  if (scenario === "fresh") Object.assign(security, { passkeys: [], recoveryCodesLeft: 10, sessions: security.sessions.slice(0, 1) });
  return {
    scenario, status, auth, security,
    password: "correct horse",
    accounts: hasAccount ? [microsoft, { id: "a2", name: "Otter_AFK", uuid: uuid(), kind: "offline", selected: false, problem: null } as Account].map((a) => ({ ...a })) : ([] as Account[]),
    offlineOnly,
    offlineAllowed: hasAccount || offlineOnly,
    values: { ...defaults, microsoftClientId: scenario === "noclientid" || scenario === "fresh" || offlineOnly ? "" : clientId } as Values,
    mods: installed && scenario !== "empty" && scenario !== "noclientid" && !offlineOnly ? manyMods() : ([] as Mod[]),
    log: alive || scenario === "crashed" ? oldLog(scenario === "crashed") : ([] as Line[]),
    signIn: null as null | { since: number },
  };
}
type World = ReturnType<typeof fresh>;

const chatter: [Line["level"], string][] = [
  ["info", "[Render thread/INFO]: Reloading ResourceManager: vanilla, fabric, sodium, modmenu"],
  ["info", "[Worker-Main-3/INFO]: Preparing spawn area: 84%"],
  ["info", "[Server thread/INFO]: Saving chunks for level 'ServerLevel[Otter Bay]'/minecraft:overworld"],
  ["warn", "[Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2104ms or 42 ticks behind"],
  ["info", "[Server thread/INFO]: RiverOtter has made the advancement [Stone Age]"],
  ["info", "[Render thread/INFO]: Stopping worker threads"],
  ["error", "[Render thread/ERROR]: Could not load sound minecraft:sounds/ambient/cave/cave24.ogg: end of stream"],
];
function oldLog(crashed: boolean): Line[] {
  const lines: Line[] = Array.from({ length: 1240 }, (_, i) => {
    const [level, text] = chatter[(i * 7 + Math.floor(i / 9)) % (i % 11 === 0 ? 7 : 3)]!;
    return { n: i + 1, time: now() - (1240 - i) * 6000, level, text };
  });
  if (crashed) crash.report.split("\n").slice(3).forEach((text) => lines.push({ n: lines.length + 1, time: now(), level: "error", text }));
  return lines;
}

let world: World = fresh((args.scenario in scenarios ? args.scenario : "ready") as Scenario);

// ---- Events ----

const listeners = new Set<ServerResponse>();
const fullStatus = (): Status => ({ ...world.status, account: world.accounts.find((a) => a.selected) ?? null });
const send = (event: string, data: unknown) => listeners.forEach((r) => r.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`));
const changed = () => send("status", fullStatus());
function log(level: Line["level"], text: string) {
  const line: Line = { n: (world.log.at(-1)?.n ?? 0) + 1, time: now(), level, text };
  world.log.push(line);
  send("log", { lines: [line] });
}
/** Later, unless another scenario was chosen by then. */
function later(ms: number, action: () => void) {
  const mine = world;
  setTimeout(() => mine === world && action(), ms);
}

const steps = [[0, "Downloading Java"], [0.2, "Downloading the game"], [0.32, "Downloading libraries"], [0.45, "Downloading assets"], [0.97, "Checking files"]] as const;
setInterval(() => {
  const { install, game } = world.status;
  if (install.state === "running") {
    install.totalBytes ||= 871 * MB;
    install.doneBytes = Math.min(install.totalBytes, install.doneBytes + (9 + Math.random() * 7) * MB);
    install.step = steps.findLast(([from]) => install.doneBytes / install.totalBytes >= from)![1];
    if (install.doneBytes >= install.totalBytes) world.status.install = { state: "ready", updating: false, step: null, doneBytes: 0, totalBytes: 0, error: null };
    changed();
  }
  if (game.state === "running") {
    game.memoryBytes = Math.min(2.4 * GB, game.memoryBytes + (Math.random() - 0.48) * 24 * MB);
    changed();
    if (Math.random() < 0.6) log(...chatter[Math.floor(Math.random() ** 2 * chatter.length)]!);
  }
}, 500);

function startGame() {
  world.log = [];
  Object.assign(world.status, { restartNeeded: false });
  Object.assign(world.status.game, { state: "starting", since: now(), memoryBytes: 210 * MB, crash: null, watched: false });
  changed();
  log("info", "[main/INFO]: Loading Minecraft 26.3 with Fabric Loader 0.20.1");
  later(1500, () => log("info", `[main/INFO]: Loading ${world.mods.filter((m) => m.enabled).length + 1} mods`));
  later(5000, () => {
    if (world.status.game.state !== "starting") return;
    Object.assign(world.status.game, { state: "running", since: now(), memoryBytes: 1.1 * GB });
    changed();
  });
}
function endGame() {
  Object.assign(world.status.game, { state: "stopped", since: now(), memoryBytes: 0, watched: false });
  world.status.restartNeeded = false;
  changed();
}

// ---- Requests ----

class Refusal extends Error {
  status: number;
  retry: number;
  constructor(status: number, message: string, retry = 0) {
    super(message);
    this.status = status;
    this.retry = retry;
  }
}
const need: (condition: unknown, status: number, message: string) => asserts condition = (condition, status, message) => {
  if (!condition) throw new Refusal(status, message);
};
const alive = () => ["starting", "running", "stopping"].includes(world.status.game.state);
const modsChanged = () => {
  if (alive()) world.status.restartNeeded = true;
  changed();
};
const totp = { totpSecret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP", totpUri: "otpauth://totp/Web%20Launcher:localhost?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Web%20Launcher&algorithm=SHA1&digits=6&period=30" };
const recoveryCodes = () => ({ recoveryCodes: Array.from({ length: 10 }, () => uuid().slice(0, 9).replace(/^(.{4})(.{4}).*/, "$1-$2")) });
const challenge = () => Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("base64url");
let wrong = 0;
function guard(right: boolean, message: string) {
  if (right) return void (wrong = 0);
  if (++wrong % 5 === 0) throw new Refusal(429, "Too many attempts. Wait 15 seconds and try again.", 15);
  throw new Refusal(403, message);
}

function planOf(id: string): { plan: Plan; entries: Entry[] } {
  const entries: Entry[] = [];
  const visit = (slug: string) => {
    const e = pick(slug);
    if (entries.includes(e)) return;
    entries.push(e);
    e.needs?.filter((n) => !world.mods.some((m) => m.id === n)).forEach(visit);
  };
  const wanted = catalog.find((e) => project(e) === id);
  need(wanted, 404, "This mod does not exist on Modrinth any more.");
  visit(wanted.slug);
  return { entries, plan: { install: entries.map((e) => ({ project: project(e), title: e.title, version: e.version, size: e.size, dependency: e !== wanted })), conflicts: entries.flatMap((e) => e.conflict ?? []) } };
}

const body = (e: Entry) => `<center><img src="https://cdn.modrinth.com/data/${project(e)}/banner.png" alt="${e.title} banner"><h1>${e.title}</h1></center>

${e.description} [Read the guide](https://example.com/guide) or [report a problem](https://example.com/issues).

[![badge](https://img.shields.io/badge/loader-fabric-blue)](https://example.com)

## What it does

- Works out of the box, **no setup needed**
- Has its own settings screen, opened from *Mod Menu*
- Plays well with \`Sodium\` and \`Lithium\`

## Compared

| Scene | Without | With |
|---|---|---|
| Village | 41 fps | 96 fps |
| Forest | 58 fps | 133 fps |

> Take a backup of your world before changing many mods at once.

\`\`\`json
{ "enabled": true, "radius": 64 }
\`\`\`

<details><summary>Is it safe?</summary>
<script>document.title = "broken"</script>
<p onclick="alert(1)">Yes. This text came from HTML, and its script did not run. <a href="javascript:alert(1)">Nor does this link.</a></p>
</details>`;

type Handler = (c: { p: string[]; q: URLSearchParams; body: any; raw: Buffer }) => unknown;
const open = new Set(["GET /api/auth/state", "POST /api/auth/setup/begin", "POST /api/auth/setup/finish", "POST /api/auth/password", "POST /api/auth/totp", "POST /api/auth/passkey/begin", "POST /api/auth/passkey/finish", "POST /api/auth/logout"]);
const mod = (file: string) => {
  const found = world.mods.find((m) => m.file === file);
  need(found, 404, "This mod is no longer there. Reload the page.");
  return found;
};
const state = () => world.auth;
const enter = () => {
  world.auth = { setup: false, step: "done", methods: world.security.passkeys.length ? ["totp", "passkey"] : ["totp"] };
  return world.auth;
};
const settingsAnswer = () => ({ values: world.values, defaults, limits, offlineOnly: world.offlineOnly });

const routes: Record<string, Handler> = {
  "GET /api/auth/state": state,
  "POST /api/auth/setup/begin": ({ body }) => {
    need(world.auth.setup, 409, "This server already has an owner. Sign in instead.");
    guard(body.code === "K7QF-2MXD", "This setup code is not right. Copy it from where Web Launcher was started.");
    need(body.password?.length >= 10, 400, "The password needs at least 10 characters.");
    world.password = body.password;
    return totp;
  },
  "POST /api/auth/setup/finish": ({ body }) => {
    guard(body.totp === "123456", "This code is not right. Check that the phone's clock is set automatically.");
    enter();
    return recoveryCodes();
  },
  "POST /api/auth/password": ({ body }) => {
    guard(body.password === world.password, "This password is not right.");
    return (world.auth = { setup: false, step: "second", methods: world.security.passkeys.length ? ["totp", "passkey"] : ["totp"] });
  },
  "POST /api/auth/totp": ({ body }) => {
    guard(body.code === "123456" || /^[\da-f]{4}-[\da-f]{4}$/.test(body.code), "This code is not right, or it was used already. Wait for the next one.");
    return enter();
  },
  "POST /api/auth/passkey/begin": () => ({ challenge: challenge(), rpId: "localhost", timeout: 60000, userVerification: "preferred", allowCredentials: [] }),
  "POST /api/auth/passkey/finish": () => enter(),
  "POST /api/auth/logout": () => (world.auth = { setup: false, step: "password", methods: [] }),
  "GET /api/auth/security": () => world.security,
  "POST /api/auth/passkeys/begin": () => ({
    challenge: challenge(), rp: { id: "localhost", name: "Web Launcher" }, user: { id: "b3duZXI", name: "owner", displayName: "Owner" }, timeout: 60000,
    pubKeyCredParams: [{ type: "public-key", alg: -7 }, { type: "public-key", alg: -257 }], excludeCredentials: [], authenticatorSelection: { userVerification: "preferred", residentKey: "preferred" },
  }),
  "POST /api/auth/passkeys/finish": ({ body }) => void world.security.passkeys.push({ id: uuid(), name: body.name, created: now(), lastUsed: null }),
  "DELETE /api/auth/passkeys/:": ({ p }) => void (world.security.passkeys = world.security.passkeys.filter((k) => k.id !== p[0])),
  "POST /api/auth/password/change": ({ body }) => {
    guard(body.current === world.password, "The current password is not right.");
    world.password = body.next;
    world.security.sessions = world.security.sessions.filter((s) => s.current);
  },
  "POST /api/auth/totp/begin": () => totp,
  "POST /api/auth/totp/finish": ({ body }) => {
    guard(body.password === world.password, "This password is not right.");
    guard(body.totp === "123456", "This code is not right. Wait for the next one.");
  },
  "POST /api/auth/recovery": ({ body }) => {
    guard(body.password === world.password, "This password is not right.");
    world.security.recoveryCodesLeft = 10;
    return recoveryCodes();
  },
  "DELETE /api/auth/sessions/:": ({ p }) => void (world.security.sessions = world.security.sessions.filter((s) => s.id !== p[0])),

  "GET /api/status": fullStatus,
  "POST /api/install": () => {
    need(!alive(), 409, "The game is running. Stop it first.");
    Object.assign(world.status.install, { state: "running", step: null, totalBytes: 0, error: null });
    changed();
  },
  "POST /api/install/cancel": () => {
    world.status.install.state = "missing";
    changed();
  },
  "POST /api/game/start": () => {
    need(world.status.install.state === "ready", 409, "The game is not installed yet.");
    need(world.accounts.some((a) => a.selected), 409, "Choose an account first.");
    need(!alive(), 409, "The game is already running.");
    startGame();
  },
  "POST /api/game/stop": () => {
    need(alive(), 409, "The game is not running.");
    Object.assign(world.status.game, { state: "stopping" });
    changed();
    log("info", "[Render thread/INFO]: Stopping!");
    later(3500, () => world.status.game.state === "stopping" && endGame());
  },
  "POST /api/game/kill": () => endGame(),
  "GET /api/log": ({ q }) => {
    const before = Number(q.get("before") ?? Infinity);
    return { lines: world.log.filter((l) => l.n < before).slice(-Number(q.get("limit") ?? 500)) };
  },

  "GET /api/accounts": () => ({ accounts: world.accounts, offlineAllowed: world.offlineAllowed, microsoftReady: !world.offlineOnly && !!world.values.microsoftClientId, offlineOnly: world.offlineOnly }),
  "POST /api/accounts/microsoft/begin": () => {
    need(!world.offlineOnly, 403, "Microsoft sign-in is disabled in offline-only mode.");
    world.signIn = { since: now() };
    return { code: "HK4T9WPN", url: "https://www.microsoft.com/link", expires: now() + 15 * minute };
  },
  "GET /api/accounts/microsoft/poll": () => {
    need(world.signIn, 409, "No sign-in is under way.");
    if (now() - world.signIn.since < 12_000) return { state: "waiting", error: null };
    world.signIn = null;
    if (!world.accounts.some((a) => a.id === "a1")) {
      world.accounts.forEach((a) => (a.selected = false));
      world.accounts.unshift({ ...microsoft });
    }
    world.offlineAllowed = true;
    changed();
    return { state: "done", error: null };
  },
  "POST /api/accounts/microsoft/cancel": () => void (world.signIn = null),
  "POST /api/accounts/offline": ({ body }) => {
    need(world.offlineAllowed, 403, "Sign in with a Microsoft account that owns the game first.");
    need(/^[!-~]{1,16}$/.test(body.name), 400, "A name has 1 to 16 printable ASCII characters, with no spaces.");
    need(!world.accounts.some((a) => a.name === body.name), 409, `There is already an account called ${body.name}.`);
    need(!/fail/i.test(body.name), 500, "The account could not be saved: the disk is full.");
    world.accounts.forEach((a) => (a.selected = false));
    world.accounts.push({ id: uuid(), name: body.name, uuid: uuid(), kind: "offline", selected: true, problem: null });
    changed();
  },
  "POST /api/accounts/:/select": ({ p }) => {
    world.accounts.forEach((a) => (a.selected = a.id === p[0]));
    changed();
  },
  "DELETE /api/accounts/:": ({ p }) => {
    world.accounts = world.accounts.filter((a) => a.id !== p[0]);
    changed();
  },

  "GET /api/mods": () => ({ mods: world.mods }),
  "POST /api/mods/upload": ({ q, raw }) => {
    const file = q.get("name") ?? "";
    need(!/fail/i.test(file), 400, "This jar has no fabric.mod.json, so it is not a Fabric mod.");
    need(raw.length, 400, "The file is empty.");
    need(!world.mods.some((m) => m.file === file), 409, "There is already a mod with this file name. Remove it first.");
    const name = file.replace(/(-[\d.+a-z]*)?\.jar$/i, "").replace(/[-_]/g, " ");
    const added: Mod = { file, id: name, name, version: "1.0.0", description: "Uploaded from your computer.", authors: [], enabled: true, icon: null, source: null, update: null, problem: null };
    world.mods.push(added);
    modsChanged();
    return added;
  },
  "GET /api/mods/:/icon": ({ p }) => picture(p[0]!),
  "PATCH /api/mods/:": ({ p, body }) => {
    const m = mod(p[0]!);
    m.enabled = body.enabled;
    if (m.id === "fabric-api") world.mods.filter((x) => ["modmenu", "appleskin", "xaeros-minimap"].includes(x.id)).forEach((x) => (x.problem = m.enabled ? null : "Needs Fabric API"));
    modsChanged();
    return m;
  },
  "DELETE /api/mods/:": ({ p }) => {
    world.mods = world.mods.filter((m) => m !== mod(p[0]!));
    modsChanged();
  },
  "POST /api/mods/check-updates": () => ({ mods: world.mods }),
  "POST /api/mods/:/update": ({ p }) => {
    const m = mod(p[0]!);
    need(m.update, 409, "There is no update for this mod.");
    Object.assign(m, { version: m.update.version, file: `${m.id}-${m.update.version}.jar`, source: { ...m.source!, versionId: m.update.versionId }, update: null });
    modsChanged();
    return m;
  },
  "GET /api/modrinth/search": ({ q }) => {
    const words = (q.get("q") ?? "").toLowerCase();
    const category = q.get("category");
    need(words !== "error", 502, "Modrinth did not answer. Try again in a minute.");
    const found = catalog.filter((e) => `${e.title} ${e.description}`.toLowerCase().includes(words) && (!category || e.categories.includes(category)));
    if (q.get("sort") !== "updated") found.sort((a, b) => b.downloads - a.downloads);
    const offset = Number(q.get("offset") ?? 0);
    const hits = found.slice(offset, offset + 20).map((e): Hit => ({ project: project(e), slug: e.slug, title: e.title, description: e.description, author: e.author, icon: iconOf(e), downloads: e.downloads, categories: e.categories, installed: world.mods.some((m) => m.id === e.slug) }));
    return { total: found.length, hits };
  },
  "GET /api/modrinth/icon": ({ q }) => picture(q.get("url")!),
  "GET /api/modrinth/project/:": ({ p }): Project => {
    const e = catalog.find((e) => e.slug === p[0] || project(e) === p[0]);
    need(e, 404, "Modrinth has no mod with this name.");
    return {
      project: project(e), slug: e.slug, title: e.title, description: e.description, body: body(e), icon: iconOf(e), downloads: e.downloads, license: "LGPL-3.0-only", url: `https://modrinth.com/mod/${e.slug}`,
      versions: Array.from({ length: 8 }, (_, i) => ({ id: `${project(e)}-${i}`, name: e.title, version: i ? `${e.version}-r${8 - i}` : e.version, type: i === 2 ? "beta" : "release", published: now() - (i * 19 + 2) * day, downloads: Math.round(e.downloads / 40 / (i + 1)) })),
    };
  },
  "POST /api/modrinth/plan": ({ body }) => planOf(body.project).plan,
  "POST /api/modrinth/install": ({ body }) => {
    const { entries } = planOf(body.project);
    need(!entries.some((e) => e.slug.endsWith("fail")), 502, "The download from Modrinth was damaged. Nothing was installed. Try again.");
    const added = entries.map(modOf);
    world.mods = [...world.mods.filter((m) => !added.some((a) => a.id === m.id)), ...added];
    modsChanged();
    return { mods: added };
  },

  "GET /api/settings": settingsAnswer,
  "PUT /api/settings": ({ body }) => {
    need(!world.offlineOnly || !body.values.microsoftClientId, 403, "Microsoft sign-in is disabled in offline-only mode.");
    need(!/-Xmx/.test(body.values.javaArgs), 400, "Set the memory with the memory setting, not with -Xmx.");
    world.values = body.values;
    modsChanged();
    return settingsAnswer();
  },
};

class Picture {
  svg: string;
  constructor(svg: string) {
    this.svg = svg;
  }
}
function picture(name: string): Picture {
  let hash = 7;
  for (const c of name) hash = (hash * 33 + c.charCodeAt(0)) >>> 0;
  const h = hash % 360;
  const wide = name.includes("banner");
  const [w, r] = wide ? [480, 24 + (hash % 20)] : [96, 16 + (hash % 18)];
  return new Picture(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} 96" width="${w * 1.5}" height="144"><path fill="hsl(${h} 45% 34%)" d="M0 0h${w}v96H0z"/><circle cx="${w / 2}" cy="48" r="${r}" fill="hsl(${(h + 60) % 360} 70% 72%)"/><path d="M0 96 ${w / 3} 52l${w / 4} 44z" fill="hsl(${(h + 20) % 360} 50% 22%)"/></svg>`);
}

const table = Object.entries(routes).map(([key, handler]) => ({ key, handler, pattern: new RegExp(`^${key.replace(/:/g, "([^/]+)")}$`) }));

const csp = "default-src 'self'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const types: Record<string, string> = { js: "text/javascript", css: "text/css", html: "text/html" };

async function handle(req: IncomingMessage, res: ServerResponse) {
  const url = new URL(req.url!, "http://localhost");
  const key = `${req.method} ${url.pathname}`;
  res.setHeader("content-security-policy", csp);
  const html = (text: string) => res.setHeader("content-type", "text/html; charset=utf-8").end(`<!doctype html><meta name=viewport content="width=device-width"><meta name=color-scheme content="light dark"><title>Mock</title>${text}`);

  if (url.pathname === "/__mock") {
    const next = url.searchParams.get("scenario");
    if (next && next in scenarios) {
      world = fresh(next as Scenario);
      listeners.forEach((r) => r.destroy());
      return res.writeHead(302, { location: url.searchParams.get("to") ?? (next === "fresh" ? "/#setup=K7QF-2MXD" : "/") }).end();
    }
    return html(`<h1>Mock scenarios</h1><ul>${Object.entries(scenarios).map(([id, text]) => `<li><a href="?scenario=${id}">${id}</a>: ${text}`).join("")}</ul>`);
  }
  if (url.pathname === "/play") return html(`<h1>The game picture is another page</h1><p><a href="/">Back to the launcher</a>`);
  if (!url.pathname.startsWith("/api/")) {
    const name = /^\/(app\.js|app\.css)$/.exec(url.pathname)?.[1] ?? "index.html";
    res.setHeader("content-type", `${types[name.split(".").pop()!]}; charset=utf-8`).setHeader("cache-control", "no-cache");
    return res.end(await readFile(new URL(`dist/${name}`, import.meta.url)));
  }

  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(chunk);
  const raw = Buffer.concat(chunks);
  if (req.method !== "GET") need(req.headers.origin && new URL(req.headers.origin).host === req.headers.host, 403, "This request came from another site.");
  if (!open.has(key)) need(world.auth.step === "done", 401, "Sign in first.");
  if (key === "GET /api/events") {
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    listeners.add(res);
    req.on("close", () => listeners.delete(res));
    res.on("close", () => listeners.delete(res));
    return res.write(`event: status\ndata: ${JSON.stringify(fullStatus())}\n\n`);
  }
  for (const { pattern, handler } of table) {
    const found = pattern.exec(key);
    if (!found) continue;
    const json = req.headers["content-type"]?.includes("json") && raw.length ? JSON.parse(raw.toString()) : {};
    const answer = handler({ p: found.slice(1).map(decodeURIComponent), q: url.searchParams, body: json, raw });
    if (answer instanceof Picture) return res.setHeader("content-type", "image/svg+xml").end(answer.svg);
    // Copied now, because the world may change while the delay passes.
    const text = JSON.stringify(answer ?? {});
    await new Promise((r) => setTimeout(r, Number(args.slow)));
    return res.setHeader("content-type", "application/json").end(text);
  }
  throw new Refusal(404, "There is nothing at this address.");
}

createServer((req, res) => {
  handle(req, res).catch((error) => {
    const { status = 500, retry = 0 } = error as Refusal;
    if (status === 500 && !(error instanceof Refusal)) console.error(error);
    if (retry) res.setHeader("retry-after", String(retry));
    res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify({ error: error.message }));
  });
}).listen(Number(args.port), "127.0.0.1", () => console.log(`Mock on http://localhost:${args.port}, scenarios at /__mock`));
