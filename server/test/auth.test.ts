import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { createApp } from "../src/app.ts";
import { isLoopbackRedirect } from "../src/auth/web.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import type { Mailer } from "../src/email.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
const sql = connect(databaseUrl ?? "postgres://invalid");
const sent: { to: string; link: string }[] = [];
const mailer: Mailer = { sendSignInLink: async (to, link) => void sent.push({ to, link }) };
const config = loadConfig({ DATABASE_URL: databaseUrl ?? "x", PUBLIC_URL: "http://kune.test" });
const app = createApp(sql, config, mailer);
const REDIRECT = "http://127.0.0.1:53111/callback";

const device = (overrides: Record<string, string> = {}) => ({
    id: "01930000-0000-7000-8000-000000000001",
    name: "Test laptop",
    public_key: "ab".repeat(32),
    platform: "windows",
    version: "0.1.0",
    ...overrides,
});

beforeAll(async () => {
    if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");
    await sql`drop schema public cascade`;
    await sql`create schema public`;
    await migrate(sql);
});

afterAll(() => sql.close());

function form(fields: Record<string, string>) {
    return { method: "POST", body: new URLSearchParams(fields) };
}

async function signInByEmail(email: string) {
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

async function exchange(body: Record<string, unknown>) {
    return app.request("/api/auth/token", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
    });
}

describe("desktop sign-in", () => {
    test("email link → code → tokens → me → refresh → logout", async () => {
        const { code, verifier, token } = await signInByEmail("Ada@Example.com");
        expect((await app.request("/auth/email/verify", form({ token }))).status).toBe(400);

        const response = await exchange({
            grant_type: "authorization_code",
            code,
            code_verifier: verifier,
            redirect_uri: REDIRECT,
            device: device(),
        });
        expect(response.status).toBe(200);
        const tokens = await response.json() as any;
        expect(tokens.user.email).toBe("ada@example.com");
        expect(tokens.device.name).toBe("Test laptop");

        const reused = await exchange({ grant_type: "authorization_code", code, code_verifier: verifier, redirect_uri: REDIRECT, device: device() });
        expect(reused.status).toBe(401);

        const me = await app.request("/api/me", { headers: { Authorization: `Bearer ${tokens.access_token}` } });
        expect(me.status).toBe(200);
        expect((await me.json() as any).user.email).toBe("ada@example.com");

        const refreshed = await (await exchange({ grant_type: "refresh_token", refresh_token: tokens.refresh_token })).json() as any;
        expect(refreshed.access_token).not.toBe(tokens.access_token);
        const oldAccess = await app.request("/api/me", { headers: { Authorization: `Bearer ${tokens.access_token}` } });
        expect(oldAccess.status).toBe(401);

        const logout = await app.request("/api/auth/logout", {
            method: "POST",
            headers: { Authorization: `Bearer ${refreshed.access_token}` },
        });
        expect(logout.status).toBe(204);
        expect((await exchange({ grant_type: "refresh_token", refresh_token: refreshed.refresh_token })).status).toBe(401);
    });

    test("wrong PKCE verifier is rejected", async () => {
        const { code } = await signInByEmail("grace@example.com");
        const response = await exchange({
            grant_type: "authorization_code",
            code,
            code_verifier: randomToken(),
            redirect_uri: REDIRECT,
            device: device(),
        });
        expect(response.status).toBe(401);
    });

    test("reusing a rotated refresh token ends the session", async () => {
        const { code, verifier } = await signInByEmail("linus@example.com");
        const first = await (
            await exchange({ grant_type: "authorization_code", code, code_verifier: verifier, redirect_uri: REDIRECT, device: device() })
        ).json() as any;
        const second = await (await exchange({ grant_type: "refresh_token", refresh_token: first.refresh_token })).json() as any;
        expect((await exchange({ grant_type: "refresh_token", refresh_token: first.refresh_token })).status).toBe(401);
        expect((await exchange({ grant_type: "refresh_token", refresh_token: second.refresh_token })).status).toBe(401);
    });

    test("the same device ID in another account stays separate", async () => {
        const a = await signInByEmail("one@example.com");
        const b = await signInByEmail("two@example.com");
        const ta = await (
            await exchange({ grant_type: "authorization_code", code: a.code, code_verifier: a.verifier, redirect_uri: REDIRECT, device: device() })
        ).json() as any;
        await exchange({ grant_type: "authorization_code", code: b.code, code_verifier: b.verifier, redirect_uri: REDIRECT, device: device() });
        const me = await app.request("/api/me", { headers: { Authorization: `Bearer ${ta.access_token}` } });
        expect((await me.json() as any).user.email).toBe("one@example.com");
    });

    test("email sign-ins are rate limited", async () => {
        for (let i = 0; i < 3; i++) await signInByEmail("spam@example.com");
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
        expect((await app.request("/auth/email", form({ request: requestId, email: "spam@example.com" }))).status).toBe(429);
    });

    test("only loopback callbacks are accepted", () => {
        expect(isLoopbackRedirect("http://127.0.0.1:5000/callback")).toBe(true);
        expect(isLoopbackRedirect("http://localhost:5000/callback")).toBe(true);
        expect(isLoopbackRedirect("https://127.0.0.1:5000/callback")).toBe(false);
        expect(isLoopbackRedirect("http://evil.com:5000/callback")).toBe(false);
        expect(isLoopbackRedirect("http://127.0.0.1/callback")).toBe(false);
        expect(isLoopbackRedirect("http://127.0.0.1:5000/other")).toBe(false);
        expect(isLoopbackRedirect("http://127.0.0.1.evil.com:5000/callback")).toBe(false);
    });
});
