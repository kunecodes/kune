import { Hono } from "hono";
import { revokeKey } from "../auth/accounts.ts";
import { type AuthEnv, requireAuth, UUID } from "../auth/api.ts";
import type { Db } from "../db.ts";
import type { Relay } from "../relay/relay.ts";

export interface DeviceRow {
    id: string;
    name: string;
    platform: string;
    version: string;
    public_key: string;
    created_at: Date;
    last_seen_at: Date;
    accepts_remote: boolean;
}

const MAX_NAME = 100;

export async function activeDevices(sql: Db, userId: string): Promise<DeviceRow[]> {
    return sql`
        select id, name, platform, version, public_key, created_at, last_seen_at, accepts_remote
        from devices where user_id = ${userId} and revoked_at is null
        order by created_at`;
}

export function devicesApi(sql: Db, relay: Relay) {
    const app = new Hono<AuthEnv>();
    app.use(requireAuth(sql));

    const view = (userId: string, row: DeviceRow, current: string) => ({
        ...row,
        online: relay.isOnline(userId, row.id),
        current: row.id === current,
    });

    app.get("/", async (c) => {
        const { user, device } = c.get("auth");
        const rows = await activeDevices(sql, user.id);
        return c.json({ devices: rows.map((row) => view(user.id, row, device.id)) });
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
        relay.deviceChanged(user.id, row);
        return c.json(view(user.id, row, device.id));
    });

    app.delete("/:id", async (c) => {
        const { user, device } = c.get("auth");
        const id = c.req.param("id").toLowerCase();
        if (!UUID.test(id)) return c.json({ error: "invalid_request", error_description: "Expected a device ID." }, 400);
        if (id === device.id) {
            return c.json({ error: "invalid_request", error_description: "Sign out to remove this device." }, 400);
        }
        const revoked = await sql.begin(async (tx) => {
            const [row] = await tx`
                update devices set revoked_at = now()
                where user_id = ${user.id} and id = ${id} and revoked_at is null
                returning public_key`;
            if (!row) return null;
            await tx`
                update sessions set revoked_at = now()
                where user_id = ${user.id} and device_id = ${id} and revoked_at is null`;
            return revokeKey(tx, user.id, id, row.public_key, "removed");
        });
        if (!revoked) return c.json({ error: "not_found", error_description: "No such device." }, 404);
        relay.deviceRemoved(user.id, revoked);
        return c.body(null, 204);
    });

    return app;
}
