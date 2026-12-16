import { type Context, Hono } from "hono";
import { type AuthEnv, requireAuth } from "./auth/api.ts";
import type { Db } from "./db.ts";
import type { Relay } from "./relay.ts";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export const MAX_DEVICE_NAME = 100;

export interface Device {
    id: string;
    name: string;
    public_key: string;
    platform: string;
    version: string;
    created_at: number;
    last_seen_at: number;
    current: boolean;
    // Connected to the relay right now, and letting the account's other devices in.
    online: boolean;
    accepting: boolean;
}

// Signed-in devices only: a device whose sessions all ended has nothing left to manage.
async function listDevices(sql: Db, relay: Relay, userId: string, currentId: string): Promise<Device[]> {
    const rows = await sql`
        select d.id, d.name, d.public_key, d.platform, d.version, d.created_at, d.last_seen_at
        from devices d
        where d.user_id = ${userId} and d.revoked_at is null
          and exists (
              select 1 from sessions s
              where s.user_id = d.user_id and s.device_id = d.id
                and s.revoked_at is null and s.refresh_expires_at > now())
        order by d.id = ${currentId} desc, d.last_seen_at desc`;
    return rows.map((row: any) => toDevice(row, relay.presence(userId, row.id), currentId));
}

function toDevice(row: any, presence: { online: boolean; accepting: boolean }, currentId: string): Device {
    return {
        id: row.id,
        name: row.name,
        public_key: row.public_key,
        platform: row.platform,
        version: row.version,
        created_at: new Date(row.created_at).getTime(),
        last_seen_at: new Date(row.last_seen_at).getTime(),
        current: row.id === currentId,
        online: presence.online,
        accepting: presence.accepting,
    };
}

export function devicesApi(sql: Db, relay: Relay) {
    const app = new Hono<AuthEnv>();
    app.use(requireAuth(sql));

    app.get("/", async (c) => {
        const { user, device } = c.get("auth");
        return c.json({ devices: await listDevices(sql, relay, user.id, device.id) });
    });

    app.patch("/:id", async (c) => {
        const { user, device } = c.get("auth");
        const id = c.req.param("id").toLowerCase();
        let body: Record<string, unknown>;
        try {
            body = await c.req.json();
        } catch {
            return c.json({ error: "invalid_request", error_description: "Expected a JSON body." }, 400);
        }
        const name = typeof body.name === "string" ? body.name.trim() : "";
        if (!name || name.length > MAX_DEVICE_NAME) {
            return c.json(
                { error: "invalid_request", error_description: `A name is 1 to ${MAX_DEVICE_NAME} characters.` },
                400,
            );
        }
        if (!UUID.test(id)) return notFound(c);
        const [row] = await sql`
            update devices set name = ${name}
            where user_id = ${user.id} and id = ${id} and revoked_at is null
            returning id, name, public_key, platform, version, created_at, last_seen_at`;
        if (!row) return notFound(c);
        return c.json(toDevice(row, relay.presence(user.id, id), device.id));
    });

    app.delete("/:id", async (c) => {
        const { user } = c.get("auth");
        const id = c.req.param("id").toLowerCase();
        if (!UUID.test(id)) return notFound(c);
        const revoked = await sql.begin(async (tx) => {
            const rows = await tx`
                update devices set revoked_at = now()
                where user_id = ${user.id} and id = ${id} and revoked_at is null
                returning id`;
            await tx`
                update sessions set revoked_at = now()
                where user_id = ${user.id} and device_id = ${id} and revoked_at is null`;
            return rows.length > 0;
        });
        if (!revoked) return notFound(c);
        relay.disconnect(user.id, id);
        return c.body(null, 204);
    });

    return app;
}

function notFound(c: Context<AuthEnv>) {
    return c.json({ error: "not_found", error_description: "That device isn't signed in to your account." }, 404);
}
