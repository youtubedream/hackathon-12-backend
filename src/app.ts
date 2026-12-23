import { Hono } from "hono";
import { logger } from "hono/logger";
import { labRoutes } from "./lab.js";

export function createApp() {
  const app = new Hono();
  app.use(logger());
  app.get("/", (c) => c.json({ service: "hackathon-12-backend", status: "ok" }));
  app.get("/healthz", (c) => c.text("ok"));
  app.route("/api/lab", labRoutes());
  return app;
}
