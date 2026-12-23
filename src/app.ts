import { auth, callbackPath } from "./auth.js";
import { readFileSync } from "node:fs";
import { Hono } from "hono";
import { etag } from "hono/etag";
import { logger } from "hono/logger";
import { labRoutes } from "./lab.js";

// The built game. Missing in development, where "/" reports the API status instead.
function loadGame() {
  try {
    return readFileSync(process.env.GAME_HTML ?? "public/index.html", "utf8");
  } catch {
    return undefined;
  }
}

// The game is one file with inline script and style and makes no network requests
// of its own. Only the same origin may be called from it (the /api routes).
const gameHeaders = {
  "Content-Security-Policy": [
    "default-src 'self'",
    "script-src 'self' 'unsafe-inline'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self' data:",
    "media-src 'self' data: blob:",
    "connect-src 'self'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; "),
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "same-origin",
  "Cache-Control": "no-cache",
};

export function createApp() {
  const game = loadGame();
  const app = new Hono();
  const login = auth();
  app.route("/api/auth", login.routes);
  app.get(callbackPath, login.callback);
  app.use(logger());
  app.get("/", etag(), (c) => {
    if (!game) return c.json({ service: "hackathon-12-backend", status: "ok" });
    for (const [name, value] of Object.entries(gameHeaders)) c.header(name, value);
    return c.html(game);
  });
  app.get("/healthz", (c) => c.text("ok"));
  app.route("/api/lab", labRoutes(login));
  return app;
}
