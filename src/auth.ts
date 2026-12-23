import { createHash, randomBytes } from "node:crypto";
import { OAuth2Client, CodeChallengeMethod } from "google-auth-library";
import { Hono, type Context } from "hono";
import { deleteCookie, getSignedCookie, setSignedCookie } from "hono/cookie";

const domain = "nnn.ed.jp";
// Must match an authorized redirect URI registered for the Google OAuth client.
export const callbackPath = "/api/auth/google/callback";
const options = { path: "/", httpOnly: true, secure: true, sameSite: "Lax" } as const;
const session = "__Host-lab";
const flow = "__Host-google";
const now = () => Math.floor(Date.now() / 1000);

export function auth() {
  const { GOOGLE_CLIENT_ID: clientId, GOOGLE_CLIENT_SECRET: clientSecret,
    SESSION_SECRET: secret, AUTH_ORIGIN: origin, SCHOOL_EMAILS } = process.env;
  const allowed = SCHOOL_EMAILS?.split(",").map(s => s.trim().toLowerCase());
  const enabled = !!(clientId && clientSecret && secret && secret.length >= 32 &&
    origin && /^https:\/\/[^/?#]+$/.test(origin) && new URL(origin).origin === origin);
  const google = new OAuth2Client(clientId, clientSecret, origin + callbackPath);
  const routes = new Hono();

  async function player(c: Context) {
    if (!enabled) return;
    const raw = await getSignedCookie(c, secret!, session);
    if (!raw) return;
    const [id, expiration] = raw.split(".");
    if (/^g-[a-f0-9]{40}$/.test(id) && Number(expiration) > now()) return id;
  }
  function sameOrigin(c: Context) {
    return c.req.header("Origin") === origin;
  }

  routes.use("*", async (c, next) => {
    c.header("Cache-Control", "no-store");
    c.header("Referrer-Policy", "no-referrer");
    if (!enabled) return c.json({ error: "login not configured" }, 503);
    await next();
  });
  routes.get("/google", async c => {
    const state = randomBytes(32).toString("hex");
    const { codeVerifier, codeChallenge } = await google.generateCodeVerifierAsync();
    await setSignedCookie(c, flow, [state, codeVerifier, now()+600].join("."), secret!,
      { ...options, maxAge: 600 });
    return c.redirect(google.generateAuthUrl({
      scope: ["openid", "email"], hd: domain, state, prompt: "select_account",
      code_challenge: codeChallenge, code_challenge_method: CodeChallengeMethod.S256,
    }));
  });
  // Registered on the app at callbackPath, so it repeats the guard of routes.use("*").
  const callback = async (c: Context) => {
    c.header("Cache-Control", "no-store");
    c.header("Referrer-Policy", "no-referrer");
    if (!enabled) return c.json({ error: "login not configured" }, 503);
    const saved = await getSignedCookie(c, secret!, flow);
    deleteCookie(c, flow, options);
    const [state, codeVerifier, expires] = (saved || "").split(".");
    const code = c.req.query("code");
    if (!code || !codeVerifier || !(Number(expires) > now()) || state !== c.req.query("state")) {
      return c.json({ error: "ログインをやり直してください" }, 400);
    }
    try {
      const { tokens } = await google.getToken({ code, codeVerifier });
      if (!tokens.id_token) throw new Error("missing ID token");
      const ticket = await google.verifyIdToken({ idToken: tokens.id_token, audience: clientId });
      const claims = ticket.getPayload();
      const email = claims?.email?.toLowerCase();
      if (!claims?.sub || claims.email_verified !== true || claims.hd !== domain ||
          !email || !/^[^@\s]+@nnn\.ed\.jp$/.test(email) || (allowed && !allowed.includes(email))) {
        return c.json({ error: "利用を許可された学園アカウントでログインしてください" }, 403);
      }
      const id = "g-" + createHash("sha256").update(claims.sub).digest("hex").slice(0, 40);
      await setSignedCookie(c, session, id + "." + (now()+3600), secret!, { ...options, maxAge: 3600 });
      return c.redirect("/api/auth/me", 303);
    } catch {
      return c.json({ error: "Google認証に失敗しました" }, 401);
    }
  };
  routes.get("/me", async c => {
    const id = await player(c);
    return id ? c.json({ player: id }) : c.json({ error: "unauthorized" }, 401);
  });
  routes.post("/logout", c => {
    if (!sameOrigin(c)) return c.json({ error: "invalid origin" }, 403);
    deleteCookie(c, session, options);
    deleteCookie(c, flow, options);
    return c.body(null, 204);
  });
  return { routes, callback, player, enabled, sameOrigin };
}
