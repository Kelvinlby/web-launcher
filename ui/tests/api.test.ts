import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { ApiError, errorFrom, get, onUnauthorized, post } from "../src/api.ts";

const real = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = real;
});
const answer = (status: number, body: string, headers = {}) => {
  globalThis.fetch = async () => new Response(body, { status, headers });
};
const failed = async (p: Promise<unknown>) => {
  const error = await p.then(() => assert.fail("should fail"), (e) => e);
  assert.ok(error instanceof ApiError);
  return error;
};

test("the server's own words are used", async () => {
  answer(409, '{"error":"The game is already running."}');
  const error = await failed(post("/api/game/start"));
  assert.equal(error.message, "The game is already running.");
  assert.equal(error.status, 409);
});

test("a proxy's page or an odd body is not shown", () => {
  for (const body of ["<html>502 Bad Gateway</html>", "", '{"error":{"a":1}}', "null", "[]"]) assert.doesNotMatch(errorFrom(502, body, null).message, /html|object|null/, body);
  assert.match(errorFrom(418, "", null).message, /418/);
});

test("429 says how long to wait", async () => {
  answer(429, '{"error":"Too many attempts."}', { "retry-after": "15" });
  assert.equal((await failed(get("/x"))).retryAfter, 15);
  assert.equal(errorFrom(429, "", "Wed, 21 Oct 2026 07:28:00 GMT").retryAfter, 0);
});

test("401 anywhere is reported once", async () => {
  let calls = 0;
  onUnauthorized(() => calls++);
  answer(401, '{"error":"Sign in first."}');
  await failed(get("/api/mods"));
  assert.equal(calls, 1);
});

test("no connection, an empty answer and broken JSON", async () => {
  globalThis.fetch = async () => {
    throw new TypeError("Failed to fetch");
  };
  const lost = await failed(get("/x"));
  assert.equal(lost.status, 0);
  assert.doesNotMatch(lost.message, /fetch/);
  answer(200, "");
  assert.equal(await get("/x"), undefined);
  answer(200, "<html>");
  assert.match((await failed(get("/x"))).message, /Reload/);
});
