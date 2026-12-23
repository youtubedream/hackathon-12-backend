import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { createApp } from "../src/app.js";

import { OAuth2Client } from "google-auth-library";

const origin = "https://lab.example";
const settings = { AUTH_ORIGIN: origin, GOOGLE_CLIENT_ID: "test-client", GOOGLE_CLIENT_SECRET: "test-secret",
  SESSION_SECRET: "s".repeat(48), SCHOOL_EMAILS: "alice@nnn.ed.jp,bob@nnn.ed.jp" };
test("disabled lab routes leave the API healthy", async () => {
  delete process.env.SESSION_SECRET;
  const app = createApp();
  assert.equal((await app.request("/healthz")).status, 200);
  assert.equal((await app.request("/api/lab")).status, 503);
});

test("Hono and the Rust client manage only the caller's NetworkLab", async (t) => {
  Object.assign(process.env, settings);
  let claims = {sub:"alice", email:"alice@nnn.ed.jp", hd:"nnn.ed.jp", email_verified:true};
  t.mock.method(OAuth2Client.prototype, "getToken", async ({codeVerifier}) => {
    assert.ok(codeVerifier);
    return {tokens:{id_token:"test-id"}};
  });
  t.mock.method(OAuth2Client.prototype, "verifyIdToken", async ({audience, idToken}) => {
    assert.equal(audience, settings.GOOGLE_CLIENT_ID);
    assert.equal(idToken,"test-id");
    return { getPayload: () => claims };
  });
  const dir = await mkdtemp(join(tmpdir(), "lab-api-"));
  const labs = new Map();
  const podLogs = new Map<string, string>(); // lab UID -> lab pod log
  const base = "/apis/network.santa.dev/v1alpha1/namespaces/training/networklabs";
  let revision = 0;
  let requests = 0;
  // Only the Kubernetes HTTP boundary is simulated. Never use the developer's cluster.
  const server = createServer(async (req, res) => {
    requests++;
    const path = req.url!.split("?")[0];
    const podsBase = "/api/v1/namespaces/training/pods";
    if (req.method === "GET" && path === podsBase) {
      // The Rust client finds the player's pod by the lab UID label.
      const selector = new URL(req.url!, "http://x").searchParams.get("labelSelector");
      const uid = selector?.replace("network.santa.dev/lab=", "") ?? "";
      res.setHeader("Content-Type", "application/json");
      return res.end(JSON.stringify({ kind: "PodList", apiVersion: "v1", metadata: {},
        items: podLogs.has(uid) ? [{ metadata: { name: "pod-" + uid } }] : [] }));
    }
    if (req.method === "GET" && path.startsWith(podsBase + "/pod-") && path.endsWith("/log")) {
      return res.end(podLogs.get(path.slice(podsBase.length + 5, -4)) ?? "");
    }
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = raw && JSON.parse(raw);
    const name = req.method === "POST" ? body.metadata.name : path.slice(base.length + 1);
    assert.ok(name === aliceName || name === bobName);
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
    KUBECONFIG: config, LAB_NAMESPACE: "training", 
    CONTROLLER_BIN: resolve("controller/target/debug/santa-controller"), NO_PROXY: "127.0.0.1",
  });
  const app = createApp();
  async function login(status = 303, badState = false) {
    const start = await app.request("/api/auth/google");
    const url = new URL(start.headers.get("location")!);
    assert.equal(url.searchParams.get("code_challenge_method"), "S256");
    assert.equal(url.searchParams.get("redirect_uri"), origin + "/api/auth/google/callback");
    assert.equal(url.searchParams.get("hd"), "nnn.ed.jp");
    assert.equal((await app.request("/auth/callback?code=x&state=y")).status, 404);
    const state = badState ? "wrong" : url.searchParams.get("state");
    const response = await app.request("/api/auth/google/callback?code=example&state=" + state, {
      headers: { Cookie: start.headers.get("set-cookie")!.split(";")[0] },
    });
    assert.equal(response.status, status);
    if (status === 303) assert.equal(response.headers.get("location"), "/");
    return response.headers.getSetCookie().find(v => v.startsWith("__Host-lab="))?.split(";")[0];
  }
  const alice = (await login())!;
  async function who(Cookie: string) {
    const r = await app.request("/api/auth/me",{headers:{Cookie}});
    assert.equal(r.status,200);
    return "player-" + (await r.json()).player;
  }
  const aliceName = await who(alice);
  assert.equal(await login(400,true),undefined);
  for (const patch of [{email:"x@gmail.com"}, {email:"x@nnn.ed.jp"}, {hd:"other.edu"}, {email_verified:false}]) {
    const saved = claims;
    claims = {...saved,...patch};
    assert.equal(await login(403),undefined);
    claims = saved;
  }
  claims = {...claims,sub:"bob",email:"bob@nnn.ed.jp"};
  const bob = (await login())!;
  const bobName = await who(bob);
  assert.notEqual(aliceName,bobName);
  assert.equal((await app.request("/api/lab", {method:"POST",headers:{Cookie:alice,Origin:"https://evil.example"}})).status,403);
  assert.equal((await app.request("/api/auth/logout",{method:"POST",headers:{Cookie:bob,Origin:origin}})).status,204);
  async function call(method: string, path = "", data?: unknown, token = alice, expected = 200) {
    const res = await app.request("/api/lab" + path, {
      method,
      headers: { Cookie: token, Origin: origin, "Content-Type": "application/json" },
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
  assert.equal(first.name, aliceName);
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

  // Packet reports come from the player's own lab pod log.
  const sample = (child: string, wish: string, ttl: number) => "report " + JSON.stringify({
    child, target: "santa", wish, childAddress: "10.80.0.1", apiAddress: "192.168.1.10",
    port: 9090, hops: 2,
    packets: [{ capture: "to-api", t: 0.0005, src: "10.80.0.1", sport: 42424, dst: "192.168.1.10",
      dport: 9090, flags: "PA", ttl, length: 182, checksumOk: true, http: "POST /letters HTTP/1.1" }],
  });
  const pending = await call("GET", "/report");
  assert.deepEqual(pending.deliveries.map((d: any) => [d.child, d.state]), [["yuki", "pending"]]);
  const aliceUid = labs.get(aliceName).metadata.uid;
  const bobUid = labs.get(bobName).metadata.uid;
  podLogs.set(bobUid, sample("yuki", "絵本", 99)); // never visible to alice
  assert.equal((await call("GET", "/report")).deliveries[0].state, "pending");
  podLogs.set(aliceUid, "noise\n" + sample("yuki", "絵本", 62) + "\nreport {broken\n");
  const done = (await call("GET", "/report")).deliveries[0];
  assert.deepEqual([done.state, done.hops, done.packets[0].ttl, done.packets[0].http],
    ["delivered", 2, 62, "POST /letters HTTP/1.1"]);
  assert.equal((await call("GET", "/report", undefined, alice)).controllerStatus.phase, "Ready");
  // A report for an older wish no longer counts.
  podLogs.set(aliceUid, sample("yuki", "old wish", 62));
  assert.equal((await call("GET", "/report")).deliveries[0].state, "pending");
  podLogs.set(aliceUid, sample("yuki", "絵本", 62));
  await call("GET", "/report", undefined, "x".repeat(40), 401);
  await call("DELETE", "/links/two");
  const removed = await call("DELETE", "/nodes/north");
  assert.deepEqual(removed.topology.links, {});
  await call("PUT", "/topology", { topology: {}, resourceVersion: first.resourceVersion }, alice, 409);
  await call("PUT", "/topology", { topology: {}, resourceVersion: removed.resourceVersion });
  for (const type of ["switch", "radio", "firewall", "dns", "isp", "olt", "splitter", "ix", "transit"]) {
    const added = await call("POST", "/nodes", { type, id: type });
    assert.equal(added.topology.equipment[type], type);
  }
  await call("POST", "/nodes", { type: "switch", id: "dns" }, alice, 422);
  await call("POST", "/nodes", { type: "switch", id: "extra", wish: "x" }, alice, 400);
  await call("POST", "/nodes", { type: "unknown", id: "extra" }, alice, 400);
  await call("POST", "/links", { id: "invalid", a: "olt", b: "ix" }, alice, 422);
  await call("POST", "/links", { id: "peer", a: "isp", b: "ix" });
  const devices = await call("GET");
  assert.equal(devices.topology.links.peer.b.node, "ix");
  await call("PUT", "/topology", {
    resourceVersion: devices.resourceVersion,
    topology: { ...devices.topology, equipment: { ...devices.topology.equipment, isp: "switch" } },
  }, alice, 422);
  const deleted = await call("DELETE", "/nodes/ix");
  assert.equal(deleted.topology.equipment.ix, undefined);
  assert.deepEqual(deleted.topology.links, {});
  await call("DELETE", "", undefined, alice, 202);
  assert.deepEqual(await call("GET", "", undefined, bob), other);
  labs.get(bobName).metadata.labels = {};
  await call("DELETE", "", undefined, bob, 404);
  assert.ok(labs.has(bobName));
});
