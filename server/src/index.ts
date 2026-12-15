import { Hono } from "hono";

import { loadAllowlist } from "./allowlist";
import { type Connection, createRelay } from "./relay";

const app = new Hono();

app.get("/health", (c) => c.json({ ok: true }));

const allowlist = loadAllowlist(process.env);
if (allowlist.size === 0) {
    console.warn("[relay] no device keys in KUNE_RELAY_KEYS or KUNE_RELAY_KEYS_FILE; nobody can log in");
}
const relay = createRelay({ allowlist });

export default {
    port: Number(process.env.PORT ?? 8787),
    fetch(request: Request, server: Bun.Server<Connection>) {
        if (new URL(request.url).pathname === "/relay") {
            return relay.upgrade(request, server);
        }
        return app.fetch(request, { server });
    },
    websocket: relay.websocket
};
