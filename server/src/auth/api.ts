import { Hono } from "hono";
import { defineMiddleware } from "hono/handler";
import type { Db } from "../db.ts";
import { clientKey, MINUTE, RateLimiter, type SignInLimits } from "../limits.ts";
import type { Relay } from "../relay/relay.ts";
import { AuthError, authenticate, type Authenticated, type DeviceInfo, exchangeCode, refresh, revokeSession } from "./accounts.ts";

export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export type AuthEnv = { Variables: { auth: Authenticated } };

export function requireAuth(sql: Db) {
    return defineMiddleware<AuthEnv>(async (c, next) => {
        const header = c.req.header("Authorization") ?? "";
        const token = header.startsWith("Bearer ") ? header.slice(7) : "";
        const auth = token ? await authenticate(sql, token) : null;
        if (!auth) return c.json({ error: "invalid_token", error_description: "Sign in again." }, 401);
        c.set("auth", auth);
        await next();
    });
}

export function authApi(sql: Db, relay: Relay, limits: SignInLimits) {
    const app = new Hono<AuthEnv>();
    const tokens = new RateLimiter(limits.tokensPerMinute, MINUTE);
    const allTokens = new RateLimiter(limits.allTokensPerMinute, MINUTE);

    app.post("/token", async (c) => {
        // Not 429: apps from before there were limits sign out on any 4xx here.
        if (!tokens.take(clientKey(c)) || !allTokens.take()) {
            c.header("Retry-After", "60");
            return c.json({ error: "temporarily_unavailable", error_description: "Too many requests. Try again in a minute." }, 503);
        }
        let body: Record<string, unknown>;
        try {
            body = await c.req.json();
        } catch {
            return c.json({ error: "invalid_request", error_description: "Expected a JSON body." }, 400);
        }
        try {
            switch (body.grant_type) {
                case "authorization_code": {
                    const device = parseDevice(body.device);
                    const { code, code_verifier, redirect_uri } = body;
                    if (!device || typeof code !== "string" || typeof code_verifier !== "string" || typeof redirect_uri !== "string") {
                        throw new AuthError("invalid_request", "Missing code, code_verifier, redirect_uri or device.");
                    }
                    const { tokens, replaced } = await exchangeCode(sql, { code, codeVerifier: code_verifier, redirectUri: redirect_uri, device });
                    await relay.signedIn(tokens.user.id, device.id, replaced);
                    return c.json(tokens);
                }
                case "refresh_token": {
                    if (typeof body.refresh_token !== "string") throw new AuthError("invalid_request", "Missing refresh_token.");
                    return c.json(await refresh(sql, body.refresh_token));
                }
                default:
                    throw new AuthError("invalid_request", "Unsupported grant_type.");
            }
        } catch (error) {
            if (!(error instanceof AuthError)) throw error;
            return c.json({ error: error.code, error_description: error.message }, error.code === "invalid_request" ? 400 : 401);
        }
    });

    app.post("/logout", requireAuth(sql), async (c) => {
        await revokeSession(sql, c.get("auth").sessionId);
        relay.sessionEnded(c.get("auth").sessionId);
        return c.body(null, 204);
    });

    return app;
}

function parseDevice(value: unknown): DeviceInfo | null {
    if (typeof value !== "object" || value === null) return null;
    const device = value as Record<string, unknown>;
    const text = (key: string, max: number) => {
        const field = device[key];
        return typeof field === "string" && field.trim().length > 0 && field.length <= max ? field.trim() : null;
    };
    const id = text("id", 36);
    const name = text("name", 100);
    const publicKey = text("public_key", 64);
    const platform = text("platform", 32);
    const version = text("version", 64);
    if (!id || !UUID.test(id) || !name || !publicKey || !/^[0-9a-f]{64}$/.test(publicKey) || !platform || !version) {
        return null;
    }
    return { id: id.toLowerCase(), name, public_key: publicKey, platform, version };
}
