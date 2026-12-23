import assert from "node:assert/strict";
import { test } from "node:test";
import jsqr from "jsqr";
import { addSample, ago, bytes, count, duration, grouped, megabytes, speed, type Sample } from "../src/format.ts";
import { join } from "../src/loglines.ts";
import { qr } from "../src/qr.ts";
import { match, safeNext } from "../src/router.ts";
import { changed, invalid } from "../src/settings.ts";
import { stageOf } from "../src/stage.ts";
import type { Line, Settings, Status } from "../src/types.ts";
import { toBytes, toText } from "../src/webauthn.ts";

test("sizes, times and counts read well", () => {
  assert.equal(bytes(0), "0 B");
  assert.equal(bytes(1024), "1 KB");
  assert.equal(bytes(1536), "1.5 KB");
  assert.equal(bytes(1023.9 * 1024), "1 MB");
  assert.equal(bytes(871 * 1024 ** 2), "871 MB");
  assert.equal(bytes(7.8 * 1024 ** 3), "7.8 GB");
  assert.equal(megabytes(2048), "2 GB");
  assert.equal(megabytes(2560), "2.5 GB");
  assert.equal(megabytes(2304), "2.25 GB");
  assert.equal(megabytes(768), "768 MB");
  assert.equal(duration(-5), "0 s");
  assert.equal(duration(134 * 60_000), "2 h 14 min");
  assert.equal(duration(26 * 3_600_000), "1 day 2 h");
  assert.equal(count(148_300_000), "148.3M");
  assert.equal(ago(1000, 2000), "just now");
  assert.equal(ago(0, 3 * 3_600_000), "3 hours ago");
  assert.equal(ago(0, 90_000), "1 minute ago");
  assert.equal(ago("2026-12-20T10:00:00Z", Date.UTC(2026, 11, 22, 11)), "2 days ago");
  assert.equal(ago("nonsense"), "at an unknown time");
  assert.equal(grouped("ABCDEFGHIJ"), "ABCD EFGH IJ");
});

test("the download speed uses recent samples and survives a restart", () => {
  let samples: Sample[] = [];
  for (let s = 0; s <= 30; s++) samples = addSample(samples, { time: s * 1000, bytes: s < 20 ? 0 : (s - 20) * 500 });
  assert.equal(speed(samples), 500);
  samples = addSample(samples, { time: 31_000, bytes: 10 });
  assert.equal(speed(samples), null);
});

test("paths lead to pages", () => {
  assert.deepEqual(match("/"), { page: "home" });
  assert.deepEqual(match("/mods/"), { page: "mods" });
  assert.deepEqual(match("/mods/browse"), { page: "browse" });
  assert.deepEqual(match("/mods/browse/fabric%20api"), { page: "project", id: "fabric api" });
  assert.deepEqual(match("/login"), { page: "home" });
  for (const path of ["/nope", "/mods/x", "/log/1", "/mods/browse/a/b", "/%E0%A4%A"]) assert.deepEqual(match(path), { page: "missing" }, path);
});

test("next stays on this site", () => {
  assert.equal(safeNext("?next=/play"), "/play");
  assert.equal(safeNext("?next=%2Fmods%3Fq%3D1"), "/mods?q=1");
  for (const next of ["https://evil.example", "//evil.example", "/\\evil.example", "/\t/evil.example", "javascript:alert(1)", ""]) assert.equal(safeNext(`?next=${encodeURIComponent(next)}`), null, next);
});

const line = (n: number, time = n * 10, text = `line ${n}`): Line => ({ n, time, level: "info", text });
const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => line(from + i));

test("parts of the log join without gaps, repeats or old runs", () => {
  const numbers = (lines: Line[]) => lines.map((l) => l.n);
  assert.deepEqual(join(range(1, 5), range(4, 8)), range(1, 8));
  assert.deepEqual(join(range(6, 8), range(1, 7)), range(1, 8), "live lines came before the first page");
  assert.deepEqual(join(range(6, 8), range(1, 5)), range(1, 8), "older lines");
  assert.deepEqual(join(range(1, 3), range(9, 10)), range(9, 10), "a gap");
  assert.deepEqual(join(range(1, 3), []), range(1, 3));
  assert.deepEqual(numbers(join(range(1, 50), [line(1, 900, "new run")])), [1]);
  assert.deepEqual(numbers(join(range(20, 50), [line(1, 900, "new run"), line(2, 910)])), [1, 2]);
});

test("Home asks for the first thing that is missing", () => {
  const status = (install: string, game: string, account: unknown): Status => ({ install: { state: install }, game: { state: game }, account }) as Status;
  const account = { problem: null };
  assert.equal(stageOf(status("missing", "stopped", null)), "install");
  assert.equal(stageOf(status("running", "stopped", account)), "installing");
  assert.equal(stageOf(status("failed", "stopped", account)), "installFailed");
  assert.equal(stageOf(status("ready", "stopped", null)), "account");
  assert.equal(stageOf(status("ready", "stopped", { problem: "Sign in again" })), "signInAgain");
  assert.equal(stageOf(status("ready", "stopped", account)), "ready");
  assert.equal(stageOf(status("ready", "crashed", account)), "crashed");
  assert.equal(stageOf(status("missing", "running", null)), "running", "a living game is never hidden");
});

test("settings know what changed and what cannot be", () => {
  const values = { heapMb: 2048, viewDistance: 10, simulationDistance: 8, fpsLimit: 60, width: 1920, height: 1080, javaArgs: "", microsoftClientId: "" };
  const settings: Settings = { values, defaults: values, limits: { heapMb: [1024, 6144] }, offlineOnly: false };
  assert.deepEqual(changed(settings, { heapMb: 2048, viewDistance: 12 }), ["viewDistance"]);
  assert.deepEqual(invalid(settings, { heapMb: 4096, viewDistance: 12 }), {});
  assert.match(invalid(settings, { heapMb: 9000 }).heapMb!, /1024 to 6144/);
  assert.ok(invalid(settings, { fpsLimit: NaN }).fpsLimit);
  assert.ok(invalid(settings, { width: 800.5 }).width);
});

test("another program reads our QR codes", () => {
  const uri = "otpauth://totp/Web%20Launcher:localhost?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Web%20Launcher&algorithm=SHA1&digits=6&period=30";
  // Lengths that reach every version, 1 to 15.
  const texts = [uri, "é€", ...Array.from({ length: 41 }, (_, i) => uri.repeat(4).slice(0, 2 + i * 10))];
  const versions = new Set<number>();
  for (const text of texts) {
    const grid = qr(text);
    versions.add((grid.length - 17) / 4);
    const scale = 4;
    const size = (grid.length + 8) * scale;
    const pixels = new Uint8ClampedArray(size * size * 4).fill(255);
    grid.forEach((row, y) => row.forEach((dark, x) => {
      if (!dark) return;
      for (let i = 0; i < scale * scale; i++) pixels.fill(0, (((y + 4) * scale + Math.floor(i / scale)) * size + (x + 4) * scale + (i % scale)) * 4, (((y + 4) * scale + Math.floor(i / scale)) * size + (x + 4) * scale + (i % scale)) * 4 + 3);
    }));
    // @ts-ignore: its types miss that the module is the function's holder in Node.
    const read = (jsqr.default ?? jsqr)(pixels, size, size);
    assert.equal(read && new TextDecoder().decode(Uint8Array.from(read.binaryData)), text, `length ${text.length}`);
  }
  assert.equal(versions.size, 15);
  assert.throws(() => qr("x".repeat(500)));
});

test("base64url survives both ways", () => {
  const data = Uint8Array.from({ length: 256 }, (_, i) => i);
  assert.deepEqual(toBytes(toText(data.buffer)), data);
  assert.doesNotMatch(toText(data.buffer), /[+/=]/);
});
