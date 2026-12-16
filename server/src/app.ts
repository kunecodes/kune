import type { Server } from "bun";
import { Hono } from "hono";
import { authApi, requireAuth } from "./auth/api.ts";
import { webAuth } from "./auth/web.ts";
import type { Config } from "./config.ts";
import type { Db } from "./db.ts";
import { devicesApi } from "./devices.ts";
import type { Mailer } from "./email.ts";
import { Relay, type RelaySocket } from "./relay.ts";

export function createApp(sql: Db, config: Config, mailer: Mailer, relay = new Relay(sql)) {
    const app = new Hono();

    app.get("/health", (c) => c.json({ ok: true }));
    app.route("/auth", webAuth(sql, config, mailer));
    app.route("/api/auth", authApi(sql, relay));
    app.get("/api/me", requireAuth(sql), (c) => {
        const { user, device } = c.get("auth");
        return c.json({ user, device });
    });
    app.route("/api/devices", devicesApi(sql, relay));

    app.onError((error, c) => {
        console.error(`[server] ${c.req.method} ${c.req.path}:`, error);
        return c.json({ error: "server_error" }, 500);
    });

    return app;
}

// `/relay` upgrades before Hono sees it: Bun wants nothing returned from an upgraded request.
export function serve(app: ReturnType<typeof createApp>, relay: Relay) {
    return {
        fetch(request: Request, server: Server<RelaySocket>) {
            if (new URL(request.url).pathname === "/relay") return relay.upgrade(request, server);
            return app.fetch(request, server);
        },
        websocket: relay.websocket,
    };
}
