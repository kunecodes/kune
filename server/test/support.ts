import { afterAll, beforeAll, expect } from "bun:test";
import { createApp } from "../src/app.ts";
import { completeRequest, upsertUser } from "../src/auth/accounts.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import type { Mailer } from "../src/email.ts";
import { createRelay } from "../src/relay/relay.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const REDIRECT = "http://127.0.0.1:53111/callback";

// An app on a fresh `TEST_DATABASE_URL` schema, and signing a device in without email.
export function testApp(relayOptions: Parameters<typeof createRelay>[1] = {}) {
    const databaseUrl = Bun.env.TEST_DATABASE_URL;
    const sql = connect(databaseUrl ?? "postgres://invalid");
    const mailer: Mailer = { sendSignInLink: async () => {} };
    const config = loadConfig({ DATABASE_URL: databaseUrl ?? "x", PUBLIC_URL: "http://kune.test" });
    const relay = createRelay(sql, relayOptions);
    const app = createApp(sql, config, mailer, relay);

    beforeAll(async () => {
        if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");
        await sql`drop schema public cascade`;
        await sql`create schema public`;
        await migrate(sql);
    });

    afterAll(() => {
        relay.close();
        return sql.close();
    });

    async function signIn(email: string, id: string, device: Record<string, string> = {}) {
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
                device: { id, name: "Device", public_key: "ab".repeat(32), platform: "windows", version: "0.1.0", ...device },
            }),
        });
        expect(response.status).toBe(200);
        const tokens = (await response.json()) as any;
        return { userId: user.id, token: tokens.access_token as string, deviceName: tokens.device.name as string };
    }

    return { sql, relay, app, signIn };
}
