import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { Hono } from "hono";
import { createApp } from "../src/app.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import { clientKey, network, RateLimiter, type SignInLimits } from "../src/limits.ts";
import { createRelay } from "../src/relay/relay.ts";
import { from } from "./sign-in.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
const sql = connect(databaseUrl ?? "postgres://invalid");
const relay = createRelay(sql);

beforeAll(async () => {
    if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");
    await sql`drop schema public cascade`;
    await sql`create schema public`;
    await migrate(sql);
});

beforeEach(async () => {
    await sql`delete from emails_sent`;
});

afterAll(() => {
    relay.close();
    return sql.close();
});

function server(limits: Partial<SignInLimits> = {}, emailsPerDay = 1000) {
    let sent = 0;
    const config = loadConfig({ DATABASE_URL: databaseUrl ?? "x", EMAILS_PER_DAY: String(emailsPerDay) });
    const app = createApp(sql, config, { sendSignInLink: async () => void sent++ }, relay, { limits });
    const start = (ip: string) => {
        const { init, env } = from(ip);
        const query = new URLSearchParams({
            code_challenge: "a".repeat(43),
            code_challenge_method: "S256",
            redirect_uri: "http://127.0.0.1:5000/callback",
            state: "s",
        });
        return app.request(`/auth/desktop?${query}`, init, env);
    };
    const email = async (ip: string, address: string) => {
        const { init, env } = from(ip);
        const request = new URL((await start("192.0.2.99")).headers.get("location")!, "http://x").searchParams.get("request")!;
        const response = await app.request("/auth/email", { ...init, method: "POST", body: new URLSearchParams({ request, email: address }) }, env);
        return response.status;
    };
    const token = (ip: string) => {
        const { init, env } = from(ip);
        const body = JSON.stringify({ grant_type: "refresh_token", refresh_token: "nope" });
        return app.request("/api/auth/token", { ...init, method: "POST", body }, env);
    };
    return { start, email, token, sent: () => sent };
}

const EMAILS = { startsPerQuarterHour: 1000, allStartsPerMinute: 1000 };

describe("sign-in limits", () => {
    test("someone using up an address's emails doesn't block its owner", async () => {
        const { email } = server(EMAILS);
        for (let i = 0; i < 3; i++) expect(await email("198.51.100.1", "owner@example.com")).toBe(200);
        expect(await email("198.51.100.1", "owner@example.com")).toBe(429);
        expect(await email("198.51.100.2", "owner@example.com")).toBe(200);
    });

    test("an address gets only so many emails from everywhere", async () => {
        const { email } = server({ ...EMAILS, addressEmailsPerHour: 4 });
        for (let i = 0; i < 4; i++) expect(await email(`198.51.100.${i}`, "bombed@example.com")).toBe(200);
        expect(await email("198.51.100.9", "bombed@example.com")).toBe(429);
    });

    test("one place can't send to many addresses", async () => {
        const { email, sent } = server(EMAILS);
        for (let i = 0; i < 10; i++) expect(await email("198.51.100.1", `many-${i}@example.com`)).toBe(200);
        expect(await email("198.51.100.1", "many-10@example.com")).toBe(429);
        expect(sent()).toBe(10);
    });

    test("all emails together have a limit, also when asked for at once", async () => {
        const { email, sent } = server(EMAILS, 12);
        const burst = await Promise.all(Array.from({ length: 8 }, (_, i) => email(`198.51.100.${i}`, `all-${i}@example.com`)));
        expect(burst.filter((status) => status === 200)).toHaveLength(3);
        expect(sent()).toBe(3);

        await sql`update emails_sent set sent_at = sent_at - interval '2 hours'`;
        expect(await email("198.51.100.20", "later@example.com")).toBe(200);
        await sql`insert into emails_sent select now() - interval '3 hours' from generate_series(1, 8)`;
        expect(await email("198.51.100.21", "full@example.com")).toBe(429);
        await sql`update emails_sent set sent_at = sent_at - interval '1 day'`;
        expect(await email("198.51.100.22", "tomorrow@example.com")).toBe(200);
    });

    test("starting is limited per place and in all", async () => {
        const { start } = server({ startsPerQuarterHour: 2, allStartsPerMinute: 3 });
        expect((await start("198.51.100.1")).status).toBe(302);
        expect((await start("198.51.100.1")).status).toBe(302);
        expect((await start("198.51.100.1")).status).toBe(429);
        expect((await start("198.51.100.2")).status).toBe(302);
        expect((await start("198.51.100.3")).status).toBe(429);
    });

    test("too many token requests don't look like a refusal", async () => {
        const { token } = server({ tokensPerMinute: 2 });
        for (let i = 0; i < 2; i++) expect((await token("198.51.100.1")).status).toBe(401);
        const limited = await token("198.51.100.1");
        expect(limited.status).toBe(503);
        expect(limited.headers.get("Retry-After")).toBe("60");
        expect((await token("198.51.100.2")).status).toBe(401);
    });
});

describe("who's asking", () => {
    test("only the proxy is believed, and only what it added", async () => {
        const app = new Hono().get("/", (c) => c.text(clientKey(c)));
        const ask = async (address: string, forwarded?: string) => {
            const headers: Record<string, string> = forwarded ? { "X-Forwarded-For": forwarded } : {};
            return (await app.request("/", { headers }, { requestIP: () => ({ address }) })).text();
        };
        expect(await ask("127.0.0.1", "1.1.1.1, 203.0.113.7")).toBe("203.0.113.7");
        expect(await ask("::ffff:127.0.0.1", "203.0.113.7")).toBe("203.0.113.7");
        expect(await ask("::1", "2001:db8:1:2:3::4")).toBe("2001:db8:1:2::/64");
        expect(await ask("203.0.113.9", "1.1.1.1")).toBe("203.0.113.9");
        expect(await ask("127.0.0.1")).toBe("127.0.0.1");
    });

    test("Bun's server says who's connected", async () => {
        const app = new Hono().get("/", (c) => c.text(clientKey(c)));
        const listening = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: app.fetch });
        const ask = async (headers: Record<string, string>) => (await fetch(`http://127.0.0.1:${listening.port}/`, { headers })).text();
        expect(await ask({})).toBe("127.0.0.1");
        expect(await ask({ "X-Forwarded-For": "203.0.113.7" })).toBe("203.0.113.7");
        listening.stop(true);
    });

    test("an IPv6 network counts as one", () => {
        expect(network("2001:DB8::1")).toBe(network("2001:0db8:0:0:ffff::2"));
        expect(network("2001:db8:0:1::1")).not.toBe(network("2001:db8::1"));
        expect(network("::1")).toBe("0:0:0:0::/64");
    });
});

test("the limiter starts over after its window and forgets old keys", () => {
    const limiter = new RateLimiter(2, 1000, 3);
    expect([limiter.take("a", 0), limiter.take("a", 10), limiter.take("a", 999)]).toEqual([true, true, false]);
    expect(limiter.take("a", 1000)).toBe(true);
    for (const key of ["b", "c", "d", "e", "f"]) limiter.take(key, 1001);
    expect(limiter.size).toBeLessThanOrEqual(4);
    limiter.take("g", 5000);
    expect(limiter.size).toBe(1);
});
