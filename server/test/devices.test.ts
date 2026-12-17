import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { createApp } from "../src/app.ts";
import { completeRequest, upsertUser } from "../src/auth/accounts.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import type { Mailer } from "../src/email.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
const sql = connect(databaseUrl ?? "postgres://invalid");
const mailer: Mailer = { sendSignInLink: async () => {} };
const config = loadConfig({ DATABASE_URL: databaseUrl ?? "x", PUBLIC_URL: "http://kune.test" });
const app = createApp(sql, config, mailer);
const REDIRECT = "http://127.0.0.1:53111/callback";

const LAPTOP = "01930000-0000-7000-8000-00000000000a";
const DESKTOP = "01930000-0000-7000-8000-00000000000b";

beforeAll(async () => {
    if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");
    await sql`drop schema public cascade`;
    await sql`create schema public`;
    await migrate(sql);
});

afterAll(() => sql.close());

async function signIn(email: string, id: string, overrides: Record<string, string> = {}) {
    const user = await upsertUser(sql, { provider: "email", subject: email, email });
    const verifier = randomToken();
    const start = await app.request(
        `/auth/desktop?${new URLSearchParams({
            code_challenge: pkceChallenge(verifier),
            code_challenge_method: "S256",
            redirect_uri: REDIRECT,
            state: "s",
        })}`,
    );
    const requestId = new URL(start.headers.get("location")!, "http://x").searchParams.get("request")!;
    const code = new URL(await completeRequest(sql, requestId, user.id)).searchParams.get("code")!;
    const response = await app.request("/api/auth/token", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
            grant_type: "authorization_code",
            code,
            code_verifier: verifier,
            redirect_uri: REDIRECT,
            device: { id, name: "Device", public_key: "ab".repeat(32), platform: "windows", version: "0.1.0", ...overrides },
        }),
    });
    expect(response.status).toBe(200);
    const tokens = (await response.json()) as any;
    return { userId: user.id, token: tokens.access_token as string, deviceName: tokens.device.name as string };
}

function api(token: string, path = "", init: RequestInit = {}) {
    return app.request(`/api/devices${path}`, {
        ...init,
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    });
}

async function list(token: string) {
    const response = await api(token);
    expect(response.status).toBe(200);
    return ((await response.json()) as any).devices as any[];
}

function patch(token: string, id: string, body: unknown) {
    return api(token, `/${id}`, { method: "PATCH", body: JSON.stringify(body) });
}

async function revocations(userId: string, deviceId: string) {
    return sql`
        select public_key, reason from device_key_revocations
        where user_id = ${userId} and device_id = ${deviceId} order by revoked_at`;
}

describe("devices", () => {
    test("lists the account's devices and marks this one", async () => {
        const laptop = await signIn("list@example.com", LAPTOP, { name: "Laptop", public_key: "01".repeat(32) });
        await signIn("list@example.com", DESKTOP, { name: "Desktop", platform: "linux" });
        await signIn("other-list@example.com", "01930000-0000-7000-8000-00000000000c");

        const devices = await list(laptop.token);
        expect(devices.map((d) => [d.id, d.name, d.platform, d.current, d.accepts_remote])).toEqual([
            [LAPTOP, "Laptop", "windows", true, false],
            [DESKTOP, "Desktop", "linux", false, false],
        ]);
        expect(devices[0].public_key).toBe("01".repeat(32));
        expect(typeof devices[0].last_seen_at).toBe("string");
        expect((await app.request("/api/devices")).status).toBe(401);
    });

    test("any device can be renamed, and the name outlasts signing in again", async () => {
        const laptop = await signIn("rename@example.com", LAPTOP);
        await signIn("rename@example.com", DESKTOP, { name: "DESKTOP-4F2K" });

        const renamed = await patch(laptop.token, DESKTOP, { name: "  Gaming PC " });
        expect(renamed.status).toBe(200);
        expect(((await renamed.json()) as any).name).toBe("Gaming PC");

        const again = await signIn("rename@example.com", DESKTOP, { name: "DESKTOP-4F2K" });
        expect(again.deviceName).toBe("Gaming PC");
        expect((await list(again.token)).find((d) => d.id === DESKTOP).name).toBe("Gaming PC");

        expect((await patch(laptop.token, DESKTOP, { name: " " })).status).toBe(400);
        expect((await patch(laptop.token, DESKTOP, { name: "x".repeat(101) })).status).toBe(400);
        expect((await patch(laptop.token, DESKTOP, {})).status).toBe(400);
        expect((await patch(laptop.token, "not-a-uuid", { name: "x" })).status).toBe(400);
    });

    test("only a device itself says whether it accepts connections", async () => {
        const laptop = await signIn("accepts@example.com", LAPTOP);
        await signIn("accepts@example.com", DESKTOP);

        const own = await patch(laptop.token, LAPTOP, { accepts_remote: true });
        expect(own.status).toBe(200);
        expect(((await own.json()) as any).accepts_remote).toBe(true);

        const other = await patch(laptop.token, DESKTOP, { accepts_remote: true });
        expect(other.status).toBe(403);
        expect(((await other.json()) as any).error).toBe("forbidden");
        expect((await patch(laptop.token, LAPTOP, { accepts_remote: "yes" })).status).toBe(400);
        expect((await list(laptop.token)).map((d) => d.accepts_remote)).toEqual([true, false]);
    });

    test("another account's devices can't be seen, changed or removed", async () => {
        const mine = await signIn("mine@example.com", LAPTOP);
        const theirs = await signIn("theirs@example.com", DESKTOP);

        expect((await patch(mine.token, DESKTOP, { name: "Mine now" })).status).toBe(404);
        expect((await api(mine.token, `/${DESKTOP}`, { method: "DELETE" })).status).toBe(404);
        expect((await list(theirs.token)).map((d) => d.name)).toEqual(["Device"]);
    });

    test("removing a device ends its sessions and revokes its key", async () => {
        const laptop = await signIn("remove@example.com", LAPTOP);
        const desktop = await signIn("remove@example.com", DESKTOP, { public_key: "02".repeat(32) });

        expect((await api(laptop.token, `/${LAPTOP}`, { method: "DELETE" })).status).toBe(400);
        expect((await api(laptop.token, `/${DESKTOP}`, { method: "DELETE" })).status).toBe(204);
        expect((await api(laptop.token, `/${DESKTOP}`, { method: "DELETE" })).status).toBe(404);

        expect((await list(laptop.token)).map((d) => d.id)).toEqual([LAPTOP]);
        expect((await api(desktop.token)).status).toBe(401);
        expect(await revocations(desktop.userId, DESKTOP)).toEqual([{ public_key: "02".repeat(32), reason: "removed" }]);

        // Signing in again brings the device back, but its key stays revoked: hosts must pair it again.
        const back = await signIn("remove@example.com", DESKTOP, { public_key: "02".repeat(32) });
        expect((await list(back.token)).map((d) => d.id)).toEqual([LAPTOP, DESKTOP]);
        expect(await revocations(back.userId, DESKTOP)).toHaveLength(1);
    });

    test("a new key revokes the old one, the same key doesn't", async () => {
        const first = await signIn("rekey@example.com", LAPTOP, { public_key: "03".repeat(32) });
        await signIn("rekey@example.com", LAPTOP, { public_key: "03".repeat(32) });
        expect(await revocations(first.userId, LAPTOP)).toEqual([]);

        const rekeyed = await signIn("rekey@example.com", LAPTOP, { public_key: "04".repeat(32) });
        expect(await revocations(first.userId, LAPTOP)).toEqual([{ public_key: "03".repeat(32), reason: "key_replaced" }]);
        expect((await list(rekeyed.token))[0].public_key).toBe("04".repeat(32));
    });
});
