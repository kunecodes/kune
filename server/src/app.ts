import { Hono } from "hono";
import { authApi } from "./auth/api.ts";
import { meApi } from "./auth/me.ts";
import { webAuth } from "./auth/web.ts";
import type { Config } from "./config.ts";
import type { Db } from "./db.ts";
import { devicesApi } from "./devices/api.ts";
import type { Mailer } from "./email.ts";
import { DEFAULT_SIGN_IN_LIMITS, type SignInLimits } from "./limits.ts";
import type { Relay } from "./relay/relay.ts";

export function createApp(
    sql: Db,
    config: Config,
    mailer: Mailer,
    relay: Relay,
    options: { limits?: Partial<SignInLimits> } = {},
) {
    const limits = { ...DEFAULT_SIGN_IN_LIMITS, ...options.limits };
    const app = new Hono();

    app.get("/health", (c) => c.json({ ok: true }));
    app.route("/auth", webAuth(sql, config, mailer, limits));
    app.route("/api/auth", authApi(sql, relay, limits));
    app.route("/api/me", meApi(sql, relay));
    app.route("/api/devices", devicesApi(sql, relay));
    // Bun passes its server as the env; tests that only use `app.request` have none.
    app.get("/relay/v1", (c) => relay.upgrade(c.req.raw, c.env));

    app.onError((error, c) => {
        console.error(`[server] ${c.req.method} ${c.req.path}:`, error);
        return c.json({ error: "server_error" }, 500);
    });

    return app;
}
