import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { createApp } from "../src/app.ts";
import { isLoopbackRedirect } from "../src/auth/web.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import { signInEmail, type Mailer } from "../src/email.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
const sql = connect(databaseUrl ?? "postgres://invalid");
const sent: { to: string; link: string; expiresAt: Date }[] = [];
const mailer: Mailer = { sendSignInLink: async (to, link, expiresAt) => void sent.push({ to, link, expiresAt }) };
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

async function startSignIn() {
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

async function signInByEmail(email: string) {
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

async function exchange(body: Record<string, unknown>) {
    return app.request("/api/auth/token", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
    });
}

describe("desktop sign-in", () => {
    test("invalid email stays on the form and can be corrected", async () => {
        const { requestId } = await startSignIn();
        const before = sent.length;
        const response = await app.request("/auth/email", form({ request: requestId, email: "ada@example" }));
        expect(response.status).toBe(400);
        const page = await response.text();
        expect(page).toContain('value="ada@example"');
        expect(page).toContain('aria-invalid="true"');
        expect(page).toContain("Enter a valid email address.");
        expect(page).toContain(requestId);
        expect(sent.length).toBe(before);
    });

    test("changing email retires links sent to the previous address", async () => {
        const { requestId } = await startSignIn();
        const send = async (email: string) => {
            const result = await app.request("/auth/email", form({ request: requestId, email }));
            expect(result.status).toBe(200);
            return new URL(sent.at(-1)!.link).searchParams.get("token")!;
        };
        const old = await send("previous@example.com");
        const current = await send("current@example.com");
        expect((await app.request(`/auth/email/verify?token=${old}`)).status).toBe(400);
        expect((await app.request("/auth/email/verify", form({ token: old }))).status).toBe(400);
        expect((await app.request(`/auth/email/verify?token=${current}`)).status).toBe(200);
    });

    test("resend keeps the desktop deadline and offers a change of address", async () => {
        const { requestId } = await startSignIn();
        const [{ expires_at }] = await sql`
            update auth_requests set expires_at = date_trunc('second', now()) + interval '4 minutes'
            where id = ${requestId} returning expires_at`;
        const fields = { request: requestId, email: "resend@example.com" };
        const page = await (await app.request("/auth/email", form(fields))).text();
        expect(page).toContain("Resend link");
        expect(page).toContain(`href="/auth/sign-in?request=${requestId}"`);
        expect(page).toContain(expires_at.toISOString());
        const first = sent.at(-1)!;
        const resend = await app.request("/auth/email", form({ ...fields, resend: "1" }));
        expect(await resend.text()).toContain("We sent another link");
        const second = sent.at(-1)!;
        expect(first.link).not.toBe(second.link);
        expect(second.expiresAt).toEqual(expires_at);
        const email = signInEmail(second.link, second.expiresAt);
        expect(email.html).toContain(`href="${second.link}"`);
        expect(email.text).toContain(second.link);
        expect(email.html).toContain(expires_at.toUTCString());
        expect(email.text).toContain(expires_at.toUTCString());
        const links = await sql`select expires_at from email_tokens where request_id = ${requestId}`;
        expect(links).toHaveLength(2);
        for (const link of links) expect(link.expires_at).toEqual(expires_at);
    });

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

    test("a known device keeps its name when it signs in again", async () => {
        const first = await signIn("renamed@example.com", device({ id: "01930000-0000-7000-8000-0000000000a1" }));
        const renamed = await api(first.access_token, "PATCH", `/api/devices/${first.device.id}`, { name: "Desk" });
        expect(renamed.status).toBe(200);
        const again = await signIn("renamed@example.com", device({ id: first.device.id, name: "Hostname" }));
        expect(again.device.name).toBe("Desk");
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

async function signIn(email: string, info = device()) {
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

function api(token: string, method: string, path: string, body?: unknown) {
    return app.request(path, {
        method,
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
    });
}

describe("devices", () => {
    const LAPTOP = "01930000-0000-7000-8000-0000000000b1";
    const DESKTOP = "01930000-0000-7000-8000-0000000000b2";
    const OLD = "01930000-0000-7000-8000-0000000000b3";

    test("lists the signed-in devices, this one first", async () => {
        const old = await signIn("devices@example.com", device({ id: OLD, name: "Old" }));
        await api(old.access_token, "POST", "/api/auth/logout");
        await signIn("devices@example.com", device({ id: DESKTOP, name: "Desktop", platform: "linux" }));
        const laptop = await signIn("devices@example.com", device({ id: LAPTOP, name: "Laptop", platform: "macos" }));

        const response = await api(laptop.access_token, "GET", "/api/devices");
        expect(response.status).toBe(200);
        const { devices } = (await response.json()) as any;
        expect(devices.map((d: any) => [d.name, d.current])).toEqual([["Laptop", true], ["Desktop", false]]);
        expect(devices[0].platform).toBe("macos");
        expect(typeof devices[0].last_seen_at).toBe("number");
    });

    test("renames a device and checks the name", async () => {
        const laptop = await signIn("devices-rename@example.com", device({ id: LAPTOP }));
        const rename = (name: unknown) => api(laptop.access_token, "PATCH", `/api/devices/${LAPTOP}`, { name });
        const renamed = await rename("  Work laptop ");
        expect(renamed.status).toBe(200);
        expect(((await renamed.json()) as any).name).toBe("Work laptop");
        expect((await rename("   ")).status).toBe(400);
        expect((await rename("x".repeat(101))).status).toBe(400);
        const me = await api(laptop.access_token, "GET", "/api/me");
        expect(((await me.json()) as any).device.name).toBe("Work laptop");
    });

    test("signing out another device ends its sessions", async () => {
        const desktop = await signIn("devices-revoke@example.com", device({ id: DESKTOP }));
        const laptop = await signIn("devices-revoke@example.com", device({ id: LAPTOP }));
        expect((await api(laptop.access_token, "DELETE", `/api/devices/${DESKTOP}`)).status).toBe(204);
        expect((await api(desktop.access_token, "GET", "/api/me")).status).toBe(401);
        expect((await exchange({ grant_type: "refresh_token", refresh_token: desktop.refresh_token })).status).toBe(401);
        const { devices } = (await (await api(laptop.access_token, "GET", "/api/devices")).json()) as any;
        expect(devices.map((d: any) => d.id)).toEqual([LAPTOP]);
        expect((await api(laptop.access_token, "DELETE", `/api/devices/${DESKTOP}`)).status).toBe(404);
    });

    test("another account's devices are out of reach", async () => {
        const mine = await signIn("devices-mine@example.com", device({ id: LAPTOP }));
        const theirs = await signIn("devices-theirs@example.com", device({ id: DESKTOP }));
        expect((await api(mine.access_token, "PATCH", `/api/devices/${DESKTOP}`, { name: "Mine" })).status).toBe(404);
        expect((await api(mine.access_token, "DELETE", `/api/devices/${DESKTOP}`)).status).toBe(404);
        expect((await api(theirs.access_token, "GET", "/api/me")).status).toBe(200);
        expect((await api(mine.access_token, "DELETE", "/api/devices/not-a-uuid")).status).toBe(404);
        expect((await api("nope", "GET", "/api/devices")).status).toBe(401);
    });
});
