import type { createApp } from "../src/app.ts";
import { completeRequest, upsertUser } from "../src/auth/accounts.ts";
import type { Db } from "../src/db.ts";
import { pkceChallenge, randomToken } from "../src/tokens.ts";

const REDIRECT = "http://127.0.0.1:53111/callback";

// The `env` of a request that came through the reverse proxy from `ip`.
export const from = (ip: string) => ({
    init: { headers: { "X-Forwarded-For": ip } },
    env: { requestIP: () => ({ address: "127.0.0.1", port: 1, family: "IPv4" }) },
});

// Signs a device in without email, the way the app does after the browser step.
export async function signInDevice(app: ReturnType<typeof createApp>, sql: Db, email: string, id: string, device: Record<string, string> = {}) {
    const user = await upsertUser(sql, { provider: "email", subject: email, email });
    const verifier = randomToken();
    // Each from its own address, so tests don't run into the limits.
    const { init, env } = from(crypto.getRandomValues(new Uint8Array(4)).join("."));
    const start = await app.request(
        `/auth/desktop?${new URLSearchParams({
            code_challenge: pkceChallenge(verifier),
            code_challenge_method: "S256",
            redirect_uri: REDIRECT,
            state: "s",
        })}`,
        init,
        env,
    );
    const requestId = new URL(start.headers.get("location")!, "http://x").searchParams.get("request")!;
    const code = new URL(await completeRequest(sql, requestId, user.id)).searchParams.get("code")!;
    const request = {
        method: "POST",
        headers: { ...init.headers, "Content-Type": "application/json" },
        body: JSON.stringify({
            grant_type: "authorization_code",
            code,
            code_verifier: verifier,
            redirect_uri: REDIRECT,
            device: { id, name: "Device", public_key: "ab".repeat(32), platform: "windows", version: "0.1.0", ...device },
        }),
    };
    const response = await app.request("/api/auth/token", request, env);
    if (response.status !== 200) throw new Error(`sign-in failed: ${response.status} ${await response.text()}`);
    const tokens = (await response.json()) as any;
    return { userId: user.id as string, token: tokens.access_token as string, deviceName: tokens.device.name as string };
}
