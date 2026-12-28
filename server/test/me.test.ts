import { describe, expect, test } from "bun:test";
import { testApp } from "./support.ts";

const { sql, app, signIn } = testApp();

const LAPTOP = "01930000-0000-7000-8000-00000000000a";
const DESKTOP = "01930000-0000-7000-8000-00000000000b";

function me(token: string, method = "GET") {
    return app.request("/api/me", { method, headers: { Authorization: `Bearer ${token}` } });
}

describe("me", () => {
    test("deleting the account signs every device out and leaves nothing behind", async () => {
        const laptop = await signIn("delete@example.com", LAPTOP);
        const desktop = await signIn("delete@example.com", DESKTOP);
        const other = await signIn("keep@example.com", LAPTOP);
        const [request] = await sql`select id from auth_requests limit 1`;
        await sql`
            insert into email_tokens (token_hash, email, request_id, expires_at)
            values ('t', 'delete@example.com', ${request.id}, now() + interval '5 minutes')`;

        expect((await app.request("/api/me", { method: "DELETE" })).status).toBe(401);
        expect((await me(laptop.token, "DELETE")).status).toBe(204);
        expect((await me(laptop.token)).status).toBe(401);
        expect((await me(desktop.token)).status).toBe(401);
        expect((await me(other.token)).status).toBe(200);

        for (const table of ["identities", "devices", "sessions", "auth_codes", "device_key_revocations"]) {
            expect(await sql`select 1 from ${sql(table)} where user_id = ${laptop.userId}`).toHaveLength(0);
        }
        expect(await sql`select 1 from email_tokens where email = 'delete@example.com'`).toHaveLength(0);

        const back = await signIn("delete@example.com", LAPTOP);
        expect(back.userId).not.toBe(laptop.userId);
    });
});
