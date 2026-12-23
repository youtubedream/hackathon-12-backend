import { execFile } from "node:child_process";
import { timingSafeEqual } from "node:crypto";
import { Hono, type Context } from "hono";
import { bodyLimit } from "hono/body-limit";
import type { ContentfulStatusCode } from "hono/utils/http-status";

type LabEnv = { Variables: { player: string } };
type LabReply = { status: ContentfulStatusCode; body: Record<string, unknown> };

function players(raw?: string) {
  if (!raw) return [];
  const parsed: unknown = JSON.parse(raw);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("invalid player configuration");
  }
  const seen = new Set<string>();
  return Object.entries(parsed).map(([id, token]) => {
    if (!/^[a-z0-9][a-z0-9-]{0,47}$/.test(id) || id.endsWith("-") ||
        typeof token !== "string" || !/^[a-zA-Z0-9_-]{32,128}$/.test(token) || seen.has(token)) {
      throw new Error("invalid or duplicate player credential");
    }
    seen.add(token);
    return { id, token: Buffer.from(token) };
  });
}

// Do not forward arbitrary CLI arguments, file paths or the credential table.
function invoke(player: string, op: string, data: unknown): Promise<LabReply> {
  const { LAB_API_TOKENS: _, ...env } = process.env;
  const bin = env.CONTROLLER_BIN ?? "./controller/target/debug/santa-controller";
  return new Promise((resolve, reject) => {
    const child = execFile(bin, ["request", player], {
      timeout: 10_000,
      maxBuffer: 256 * 1024,
      env: { ...env, TOKIO_WORKER_THREADS: "1" },
    }, (error, stdout) => {
      if (error) return reject(error);
      try {
        resolve(JSON.parse(stdout));
      } catch (err) {
        reject(err);
      }
    });
    child.stdin?.on("error", reject);
    child.stdin?.end(JSON.stringify({ op, data }));
  });
}

export function labRoutes() {
  const lab = new Hono<LabEnv>();
  let credentials: ReturnType<typeof players> = [];
  try {
    credentials = players(process.env.LAB_API_TOKENS);
  } catch {
    console.error("Lab API disabled: invalid LAB_API_TOKENS");
  }
  lab.use("*", async (c, next) => {
    c.header("Cache-Control", "no-store");
    if (!credentials.length || !process.env.LAB_NAMESPACE) {
      return c.json({ error: "lab API not configured" }, 503);
    }
    const value = /^Bearer ([a-zA-Z0-9_-]{32,128})$/i.exec(c.req.header("Authorization") ?? "");
    const supplied = Buffer.from(value?.[1] ?? "");
    const player = credentials.find(({token}) =>
      supplied.length === token.length && timingSafeEqual(supplied, token));
    if (!player) {
      c.header("WWW-Authenticate", "Bearer");
      return c.json({ error: "unauthorized" }, 401);
    }
    c.set("player", player.id);
    await next();
  });
  lab.use("*", bodyLimit({ maxSize: 64 * 1024,
    onError: (c) => c.json({ error: "request too large" }, 413) }));

  let active = 0;
  async function run(c: Context<LabEnv>, op: string, data?: unknown) {
    if (active >= 8) return c.json({ error: "lab API busy" }, 503);
    active++;
    try {
      const reply = await invoke(c.var.player, op, data);
      return c.json(reply.body, reply.status);
    } catch {
      console.error("Lab controller request failed", op);
      return c.json({ error: "lab service unavailable" }, 503);
    } finally {
      active--;
    }
  }

  function json(op: string) {
    return async (c: Context<LabEnv>) => {
      const raw = await c.req.text();
      if (op === "create" && !raw) return run(c, op, {});
      if (c.req.header("content-type")?.split(";")[0].trim().toLowerCase() !== "application/json") {
        return c.json({ error: "expected application/json" }, 415);
      }
      let data: unknown;
      try {
        data = JSON.parse(raw);
      } catch {
        return c.json({ error: "invalid JSON" }, 400);
      }
      if (!data || typeof data !== "object" || Array.isArray(data)) {
        return c.json({ error: "expected JSON object" }, 400);
      }
      return run(c, op, data);
    };
  }
  lab.post("/", json("create"));
  lab.get("/", (c) => run(c, "show"));
  lab.delete("/", (c) => run(c, "delete"));
  lab.put("/topology", json("replace"));
  lab.post("/nodes", json("addNode"));
  lab.delete("/nodes/:id", (c) => run(c, "removeNode", c.req.param("id")));
  lab.post("/links", json("connect"));
  lab.delete("/links/:id", (c) => run(c, "disconnect", c.req.param("id")));
  return lab;
}
