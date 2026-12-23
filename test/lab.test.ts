import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { createApp } from "../src/app.js";

const alice = "a".repeat(40);
const bob = "b".repeat(40);

test("disabled lab routes leave the API healthy", async () => {
  delete process.env.LAB_API_TOKENS;
  const app = createApp();
  assert.equal((await app.request("/healthz")).status, 200);
  assert.equal((await app.request("/api/lab")).status, 503);
});

test("Hono and the Rust client manage only the caller's NetworkLab", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "lab-api-"));
  const labs = new Map();
  const base = "/apis/network.santa.dev/v1alpha1/namespaces/training/networklabs";
  let revision = 0;
  let requests = 0;
  // Only the Kubernetes HTTP boundary is simulated. Never use the developer's cluster.
  const server = createServer(async (req, res) => {
    requests++;
    const path = req.url!.split("?")[0];
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = raw && JSON.parse(raw);
    const name = req.method === "POST" ? body.metadata.name : path.slice(base.length + 1);
    assert.ok(name === "player-alice" || name === "player-bob");
    assert.equal(path, req.method === "POST" ? base : base + "/" + name);
    res.setHeader("Content-Type", "application/json");
    const existing = labs.get(name);
    function fail(code: number) {
      res.statusCode = code;
      res.end(JSON.stringify({ kind: "Status", status: "Failure", code,
        reason: code === 404 ? "NotFound" : "Conflict", message: "internal details" }));
    }
    if (req.method === "POST" && existing) return fail(409);
    if (req.method !== "POST" && !existing) return fail(404);
    if (req.method === "GET") return res.end(JSON.stringify(existing));
    if (req.method === "DELETE") {
      assert.deepEqual(body.preconditions, { uid: existing.metadata.uid,
        resourceVersion: existing.metadata.resourceVersion });
      labs.delete(name);
      return res.end(JSON.stringify(existing));
    }
    if (req.method === "PUT") {
      assert.equal(body.metadata.resourceVersion, existing.metadata.resourceVersion);
    } else {
      assert.equal(req.method, "POST");
      assert.equal(body.metadata.labels["network.santa.dev/player"], name.slice(7));
      body.metadata.uid = "uid-" + name;
    }
    body.metadata.resourceVersion = String(++revision);
    body.status = { phase: "Ready", message: "Lab agent ready" };
    labs.set(name, body);
    res.end(JSON.stringify(body));
  });
  t.after(async () => {
    server.close();
    await rm(dir, { recursive: true, force: true });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const addr = server.address();
  assert.ok(addr && typeof addr !== "string");
  const config = join(dir, "kubeconfig");
  await writeFile(config, JSON.stringify({
    apiVersion: "v1", kind: "Config", "current-context": "test",
    clusters: [{ name: "test", cluster: { server: "http://127.0.0.1:" + addr.port } }],
    contexts: [{ name: "test", context: { cluster: "test", user: "test" } }],
    users: [{ name: "test", user: {} }],
  }));
  Object.assign(process.env, {
    KUBECONFIG: config, LAB_NAMESPACE: "training", LAB_API_TOKENS: JSON.stringify({ alice, bob }),
    CONTROLLER_BIN: resolve("controller/target/debug/santa-controller"), NO_PROXY: "127.0.0.1",
  });
  const app = createApp();
  async function call(method: string, path = "", data?: unknown, token = alice, expected = 200) {
    const res = await app.request("/api/lab" + path, {
      method,
      headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
      body: JSON.stringify(data),
    });
    const text = await res.text();
    assert.equal(res.status, expected, method + " " + path + " " + text);
    assert.equal(res.headers.get("cache-control"), "no-store");
    return JSON.parse(text);
  }
  await call("POST", "", {}, "x".repeat(40), 401);
  await call("POST", "", { op: "delete", player: "bob" }, alice, 400);
  await call("POST", "", { junk: "x".repeat(66000) }, alice, 413);
  assert.equal(requests, 0);
  await call("GET", "", undefined, alice, 404);
  const first = await call("POST", "", { topology: {} }, alice, 201);
  assert.equal(first.name, "player-alice");
  await call("POST", "", {}, alice, 409);
  const other = await call("POST", "", undefined, bob, 201);
  assert.equal(other.topology.apis.api.listenPort, 8080);
  await call("POST", "/nodes", { type: "api", id: "santa", listenPort: 9090 });
  await call("POST", "/nodes", { type: "router", id: "north" });
  await call("POST", "/nodes", { type: "child", id: "yuki", target: "santa", wish: "絵本" });
  await call("POST", "/nodes", { type: "router", id: "santa" }, alice, 422);
  await call("POST", "/links", { id: "bad", a: "north", b: "ghost" }, alice, 422);
  await call("POST", "/links", { id: "one", a: "north", b: "santa" });
  const linked = await call("POST", "/links", { id: "two", a: "north", b: "yuki" });
  assert.equal(linked.topology.links.two.a.address, "10.80.0.5");
  assert.equal(linked.controllerStatus, null);
  assert.equal((await call("GET")).controllerStatus.phase, "Ready");
  await call("DELETE", "/links/two");
  const removed = await call("DELETE", "/nodes/north");
  assert.deepEqual(removed.topology.links, {});
  await call("PUT", "/topology", { topology: {}, resourceVersion: first.resourceVersion }, alice, 409);
  await call("PUT", "/topology", { topology: {}, resourceVersion: removed.resourceVersion });
  await call("DELETE", "", undefined, alice, 202);
  assert.deepEqual(await call("GET", "", undefined, bob), other);
  labs.get("player-bob").metadata.labels = {};
  await call("DELETE", "", undefined, bob, 404);
  assert.ok(labs.has("player-bob"));
});
