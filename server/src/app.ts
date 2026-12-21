import { Hono } from "hono";
import { authApi } from "./auth/api.ts";
import { meApi } from "./auth/me.ts";
import { webAuth } from "./auth/web.ts";
import type { Config } from "./config.ts";
import type { Db } from "./db.ts";
import { devicesApi } from "./devices/api.ts";
import type { Mailer } from "./email.ts";
import type { Relay } from "./relay/relay.ts";

export function createApp(sql: Db, config: Config, mailer: Mailer, relay: Relay) {
    const app = new Hono();

    app.get("/health", (c) => c.json({ ok: true }));
    app.route("/auth", webAuth(sql, config, mailer));
    app.route("/api/auth", authApi(sql, relay));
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
