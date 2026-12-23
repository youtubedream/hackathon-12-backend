import { strict as assert } from "node:assert";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createApp } from "../src/app.js";

test("serves the built game at / with a same-origin policy", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "game-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, "index.html");
  await writeFile(file, "<!doctype html><title>Stanter net</title><script>1</script>");
  process.env.GAME_HTML = file;
  const app = createApp();

  const res = await app.request("/");
  assert.equal(res.status, 200);
  assert.match(res.headers.get("content-type") ?? "", /text\/html/);
  assert.match(await res.text(), /Stanter net/);
  const csp = res.headers.get("content-security-policy") ?? "";
  assert.match(csp, /connect-src 'self'/);
  assert.match(csp, /frame-ancestors 'none'/);
  assert.equal(res.headers.get("x-content-type-options"), "nosniff");
  assert.equal(res.headers.get("cache-control"), "no-cache");

  // Unchanged content revalidates cheaply.
  const etag = res.headers.get("etag");
  assert.ok(etag);
  const again = await app.request("/", { headers: { "If-None-Match": etag } });
  assert.equal(again.status, 304);

  // The API keeps working next to it.
  assert.equal(await (await app.request("/healthz")).text(), "ok");
  assert.equal((await app.request("/api/lab")).status, 503);
});

test("falls back to the API status when no game is built", async () => {
  process.env.GAME_HTML = join(tmpdir(), "does-not-exist", "index.html");
  const res = await createApp().request("/");
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { service: "hackathon-12-backend", status: "ok" });
  assert.equal(res.headers.get("content-security-policy"), null);
});
