import { Hono } from "hono";
import { revokeKey } from "../auth/accounts.ts";
import { type AuthEnv, requireAuth, UUID } from "../auth/api.ts";
import type { Db } from "../db.ts";

export interface Device {
    id: string;
    name: string;
    platform: string;
    version: string;
    public_key: string;
    created_at: Date;
    last_seen_at: Date;
    accepts_remote: boolean;
    current: boolean;
}

const MAX_NAME = 100;

export function devicesApi(sql: Db) {
    const app = new Hono<AuthEnv>();
    app.use(requireAuth(sql));

    app.get("/", async (c) => {
        const { user, device } = c.get("auth");
        const rows = await sql`
            select id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote
            from devices where user_id = ${user.id} and revoked_at is null
            order by created_at`;
        return c.json({ devices: rows.map((row: Omit<Device, "current">) => ({ ...row, current: row.id === device.id })) });
    });

    app.patch("/:id", async (c) => {
        const { user, device } = c.get("auth");
        const id = c.req.param("id").toLowerCase();
        const body = await c.req.json().catch(() => null);
        if (!UUID.test(id) || typeof body !== "object" || body === null) {
            return c.json({ error: "invalid_request", error_description: "Expected a device ID and a JSON body." }, 400);
        }
        const { name, accepts_remote } = body as Record<string, unknown>;
        if (name === undefined && accepts_remote === undefined) {
            return c.json({ error: "invalid_request", error_description: "Nothing to change." }, 400);
        }
        const newName = typeof name === "string" ? name.trim() : null;
        if (name !== undefined && (!newName || newName.length > MAX_NAME)) {
            return c.json({ error: "invalid_request", error_description: `A name is 1 to ${MAX_NAME} characters.` }, 400);
        }
        if (accepts_remote !== undefined && typeof accepts_remote !== "boolean") {
            return c.json({ error: "invalid_request", error_description: "accepts_remote is true or false." }, 400);
        }
        if (accepts_remote !== undefined && id !== device.id) {
            return c.json({ error: "forbidden", error_description: "Only the device itself can change whether it accepts connections." }, 403);
        }
        const [row] = await sql`
            update devices set
                name = coalesce(${newName}::text, name),
                renamed_at = case when ${newName}::text is null then renamed_at else now() end,
                accepts_remote = coalesce(${accepts_remote ?? null}::boolean, accepts_remote)
            where user_id = ${user.id} and id = ${id} and revoked_at is null
            returning id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote`;
        if (!row) return c.json({ error: "not_found", error_description: "No such device." }, 404);
        return c.json({ ...row, current: row.id === device.id });
    });

    app.delete("/:id", async (c) => {
        const { user, device } = c.get("auth");
        const id = c.req.param("id").toLowerCase();
        if (!UUID.test(id)) return c.json({ error: "invalid_request", error_description: "Expected a device ID." }, 400);
        if (id === device.id) {
            return c.json({ error: "invalid_request", error_description: "Sign out to remove this device." }, 400);
        }
        const removed = await sql.begin(async (tx) => {
            const [row] = await tx`
                update devices set revoked_at = now()
                where user_id = ${user.id} and id = ${id} and revoked_at is null
                returning public_key`;
            if (!row) return false;
            await tx`
                update sessions set revoked_at = now()
                where user_id = ${user.id} and device_id = ${id} and revoked_at is null`;
            await revokeKey(tx, user.id, id, row.public_key, "removed");
            return true;
        });
        if (!removed) return c.json({ error: "not_found", error_description: "No such device." }, 404);
        return c.body(null, 204);
    });

    return app;
}
