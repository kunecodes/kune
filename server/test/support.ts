import { afterAll, beforeAll } from "bun:test";
import { createApp } from "../src/app.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import type { Mailer } from "../src/email.ts";
import { createRelay } from "../src/relay/relay.ts";
import { signInDevice } from "./sign-in.ts";

// An app on a fresh `TEST_DATABASE_URL` schema.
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

    const signIn = (email: string, id: string, device: Record<string, string> = {}) => signInDevice(app, sql, email, id, device);

    return { sql, relay, app, signIn };
}
