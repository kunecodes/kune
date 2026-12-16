import { expect } from "bun:test";
import { createApp } from "../src/app.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import type { Mailer } from "../src/email.ts";
import { Relay } from "../src/relay.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");

// Shared by every test file; the schema is rebuilt once per run, and the process exit closes it.
export const sql = connect(databaseUrl);
await sql`drop schema public cascade`;
await sql`create schema public`;
await migrate(sql);

export const sent: { to: string; link: string; expiresAt: Date }[] = [];
const mailer: Mailer = { sendSignInLink: async (to, link, expiresAt) => void sent.push({ to, link, expiresAt }) };
export const config = loadConfig({ DATABASE_URL: databaseUrl, PUBLIC_URL: "http://kune.test" });
export const relay = new Relay(sql);
export const app = createApp(sql, config, mailer, relay);
export const REDIRECT = "http://127.0.0.1:53111/callback";

export const device = (overrides: Record<string, string> = {}) => ({
    id: "01930000-0000-7000-8000-000000000001",
    name: "Test laptop",
    public_key: "ab".repeat(32),
    platform: "windows",
    version: "0.1.0",
    ...overrides,
});

export function form(fields: Record<string, string>) {
    return { method: "POST", body: new URLSearchParams(fields) };
}

export async function startSignIn() {
    const verifier = randomToken();
    const state = randomToken(8);
    const start = await app.request(
        `/auth/desktop?${new URLSearchParams({
            code_challenge: pkceChallenge(verifier),
            code_challenge_method: "S256",
            redirect_uri: REDIRECT,
            state,
        })}`,
    );
    expect(start.status).toBe(302);
    const requestId = new URL(start.headers.get("location")!, "http://x").searchParams.get("request")!;
    expect((await app.request(`/auth/sign-in?request=${requestId}`)).status).toBe(200);
    return { requestId, verifier, state };
}

export async function signInByEmail(email: string) {
    const { requestId, verifier, state } = await startSignIn();
    expect((await app.request("/auth/email", form({ request: requestId, email }))).status).toBe(200);
    const token = new URL(sent.at(-1)!.link).searchParams.get("token")!;
    expect((await app.request(`/auth/email/verify?token=${token}`)).status).toBe(200);
    const verified = await app.request("/auth/email/verify", form({ token }));
    expect(verified.status).toBe(302);
    const callback = new URL(verified.headers.get("location")!);
    expect(`${callback.origin}${callback.pathname}`).toBe(REDIRECT);
    expect(callback.searchParams.get("state")).toBe(state);
    return { code: callback.searchParams.get("code")!, verifier, token };
}

export async function exchange(body: Record<string, unknown>) {
    return app.request("/api/auth/token", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
    });
}

export async function signIn(email: string, info = device()) {
    const { code, verifier } = await signInByEmail(email);
    const response = await exchange({
        grant_type: "authorization_code",
        code,
        code_verifier: verifier,
        redirect_uri: REDIRECT,
        device: info,
    });
    expect(response.status).toBe(200);
    return (await response.json()) as any;
}

export function api(token: string, method: string, path: string, body?: unknown) {
    return app.request(path, {
        method,
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
    });
}
