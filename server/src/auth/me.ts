import { Hono } from "hono";
import type { Db } from "../db.ts";
import type { Relay } from "../relay/relay.ts";
import { deleteUser } from "./accounts.ts";
import { type AuthEnv, requireAuth } from "./api.ts";

export function meApi(sql: Db, relay: Relay) {
    const app = new Hono<AuthEnv>();
    app.use(requireAuth(sql));

    app.get("/", (c) => {
        const { user, device } = c.get("auth");
        return c.json({ user, device });
    });

    app.delete("/", async (c) => {
        const { user } = c.get("auth");
        await deleteUser(sql, user);
        relay.accountDeleted(user.id);
        return c.body(null, 204);
    });

    return app;
}
