import { Hono, type Context } from "hono";
import { deleteCookie, getCookie, setCookie } from "hono/cookie";
import type { Config } from "../config.ts";
import type { Db } from "../db.ts";
import type { Mailer } from "../email.ts";
import { clientKey, MINUTE, RateLimiter, type SignInLimits } from "../limits.ts";
import { hashToken, minutesFromNow, randomToken } from "../tokens.ts";
import { AuthError, completeRequest, upsertUser } from "./accounts.ts";
import { checkEmailPage, confirmEmailPage, errorPage, signInPage } from "./pages.ts";

const REQUEST_TTL_MINUTES = 15;
const EMAIL_LOCK = 7_234_002;
const GITHUB_STATE_COOKIE = "kune_github_state";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

export function webAuth(sql: Db, config: Config, mailer: Mailer, limits: SignInLimits) {
    const app = new Hono();
    const pages = new RateLimiter(limits.pagesPerMinute, MINUTE);
    const starts = new RateLimiter(limits.startsPerQuarterHour, 15 * MINUTE);
    const allStarts = new RateLimiter(limits.allStartsPerMinute, MINUTE);
    const emails = new RateLimiter(limits.emailsPerHour, 60 * MINUTE);
    const addressEmails = new RateLimiter(limits.addressEmailsPerQuarterHour, 15 * MINUTE);
    for (const font of ["Geist-Regular.ttf", "Geist-Medium.ttf", "Geist-SemiBold.ttf"]) {
        const file = Bun.file(new URL(`../../../assets/fonts/${font}`, import.meta.url));
        app.get(`/${font}`, () => new Response(file, {
            headers: { "Content-Type": "font/ttf", "Cache-Control": "public, max-age=86400" },
        }));
    }

    const fail = (c: Context, message: string, status: 400 | 403 | 429 | 502 = 400) =>
        c.html(errorPage(message), status);

    // After the fonts, so they don't count.
    app.use(async (c, next) => {
        if (!pages.take(clientKey(c))) return fail(c, "Too many requests. Wait a minute and try again.", 429);
        await next();
    });

    app.get("/desktop", async (c) => {
        const challenge = c.req.query("code_challenge") ?? "";
        const method = c.req.query("code_challenge_method");
        const redirectUri = c.req.query("redirect_uri") ?? "";
        const state = c.req.query("state") ?? "";
        if (!/^[A-Za-z0-9_-]{43}$/.test(challenge) || method !== "S256") return fail(c, "Missing or invalid PKCE challenge.");
        if (!isLoopbackRedirect(redirectUri)) return fail(c, "Invalid redirect address.");
        if (!state || state.length > 200) return fail(c, "Missing or invalid state.");
        if (!starts.take(clientKey(c)) || !allStarts.take()) {
            return fail(c, "Too many sign-ins. Wait a few minutes and try again.", 429);
        }
        const id = Bun.randomUUIDv7();
        await sql`
            insert into auth_requests (id, code_challenge, redirect_uri, client_state, expires_at)
            values (${id}, ${challenge}, ${redirectUri}, ${state}, ${minutesFromNow(REQUEST_TTL_MINUTES)})`;
        return c.redirect(`/auth/sign-in?request=${id}`);
    });

    app.get("/sign-in", async (c) => {
        const id = c.req.query("request") ?? "";
        if (!(await pendingRequest(sql, id))) return fail(c, "This sign-in has expired.");
        return c.html(signInPage(id, config.github !== null));
    });

    app.get("/github", async (c) => {
        const github = config.github;
        if (!github) return fail(c, "GitHub sign-in isn't set up on this server.");
        const id = c.req.query("request") ?? "";
        if (!(await pendingRequest(sql, id))) return fail(c, "This sign-in has expired.");
        const state = randomToken();
        await sql`update auth_requests set github_state = ${state} where id = ${id}`;
        setCookie(c, GITHUB_STATE_COOKIE, state, {
            httpOnly: true,
            secure: config.publicUrl.startsWith("https://"),
            sameSite: "Lax",
            path: "/auth/github",
            maxAge: REQUEST_TTL_MINUTES * 60,
        });
        const url = new URL("https://github.com/login/oauth/authorize");
        url.searchParams.set("client_id", github.clientId);
        url.searchParams.set("redirect_uri", `${config.publicUrl}/auth/github/callback`);
        url.searchParams.set("scope", "read:user user:email");
        url.searchParams.set("state", state);
        return c.redirect(url.toString());
    });

    app.get("/github/callback", async (c) => {
        const github = config.github;
        if (!github) return fail(c, "GitHub sign-in isn't set up on this server.");
        const state = c.req.query("state");
        const code = c.req.query("code");
        const cookie = getCookie(c, GITHUB_STATE_COOKIE);
        deleteCookie(c, GITHUB_STATE_COOKIE, { path: "/auth/github" });
        if (!state || !code || state !== cookie) return fail(c, "GitHub sign-in was cancelled or didn't match.", 403);
        const [request] = await sql`
            select id from auth_requests
            where github_state = ${state} and completed_at is null and expires_at > now()`;
        if (!request) return fail(c, "This sign-in has expired.");
        let profile: GitHubProfile;
        try {
            profile = await fetchGitHubProfile(github, code, `${config.publicUrl}/auth/github/callback`);
        } catch (error) {
            console.error("[auth] GitHub sign-in failed:", error);
            return fail(c, "Couldn't reach GitHub. Try again.", 502);
        }
        if (!profile.email) return fail(c, "Your GitHub account has no verified primary email.");
        const user = await upsertUser(sql, {
            provider: "github",
            subject: String(profile.id),
            email: profile.email,
            name: profile.name ?? profile.login,
            avatarUrl: profile.avatarUrl,
        });
        return finish(c, request.id, user.id);
    });

    app.post("/email", async (c) => {
        const body = await c.req.parseBody();
        const id = String(body.request ?? "");
        const email = String(body.email ?? "").trim().toLowerCase();
        const request = await pendingRequest(sql, id);
        if (!request) return fail(c, "This sign-in has expired.");
        const emailError = (message: string, status: 400 | 429 | 502) =>
            c.html(signInPage(id, config.github !== null, email, message), status);
        if (!EMAIL.test(email) || email.length > 254) return emailError("Enter a valid email address.", 400);
        const client = clientKey(c);
        if (!addressEmails.take(`${client} ${email}`) || !emails.take(client)) {
            return emailError("Too many sign-in emails. Wait a few minutes.", 429);
        }
        const token = randomToken();
        const refused = await sql.begin(async (tx) => {
            // One at a time, so the counts hold.
            await tx`select pg_advisory_xact_lock(${EMAIL_LOCK})`;
            const [{ count }] = await tx`
                select count(*)::int as count from email_tokens
                where email = ${email} and created_at > ${minutesFromNow(-60)}`;
            if (count >= limits.addressEmailsPerHour) return "Too many sign-in emails. Try again in an hour.";
            await tx`delete from emails_sent where sent_at < ${minutesFromNow(-24 * 60)}`;
            const [sent] = await tx`
                select count(*)::int as day,
                       (count(*) filter (where sent_at > ${minutesFromNow(-60)}))::int as hour
                from emails_sent`;
            // A quarter of the day's at most in an hour, so a burst can't take the whole day's.
            if (sent.day >= config.emailsPerDay || sent.hour >= Math.ceil(config.emailsPerDay / 4)) {
                console.warn(`[auth] sign-in email limit reached: ${sent.hour} in an hour, ${sent.day} in a day`);
                return "We can't send more sign-in emails right now. Try again later.";
            }
            await tx`insert into emails_sent default values`;
            await tx`select id from auth_requests where id = ${id} for update`;
            await tx`
                update email_tokens set expires_at = now()
                where request_id = ${id} and email <> ${email} and expires_at > now()`;
            await tx`
                insert into email_tokens (token_hash, email, request_id, expires_at)
                values (${hashToken(token)}, ${email}, ${id}, ${request.expires_at})`;
            return null;
        });
        if (refused) return emailError(refused, 429);
        try {
            await mailer.sendSignInLink(email, `${config.publicUrl}/auth/email/verify?token=${token}`, request.expires_at);
        } catch (error) {
            console.error("[auth] sending sign-in email failed:", error);
            return emailError("Couldn't send the email. Try again.", 502);
        }
        return c.html(checkEmailPage(id, email, request.expires_at, body.resend === "1"));
    });

    // Opening the link only shows a button: mail scanners follow links, and that mustn't sign anyone in.
    app.get("/email/verify", async (c) => {
        const token = c.req.query("token") ?? "";
        const [row] = await sql`
            select email from email_tokens
            where token_hash = ${hashToken(token)} and used_at is null and expires_at > now()`;
        if (!row) return fail(c, "This sign-in link has expired or was already used.");
        return c.html(confirmEmailPage(token, row.email));
    });

    app.post("/email/verify", async (c) => {
        const body = await c.req.parseBody();
        const token = String(body.token ?? "");
        const [row] = await sql`
            update email_tokens set used_at = now()
            where token_hash = ${hashToken(token)} and used_at is null and expires_at > now()
            returning email, request_id`;
        if (!row) return fail(c, "This sign-in link has expired or was already used.");
        const user = await upsertUser(sql, { provider: "email", subject: row.email, email: row.email });
        return finish(c, row.request_id, user.id);
    });

    async function finish(c: Context, requestId: string, userId: string) {
        try {
            return c.redirect(await completeRequest(sql, requestId, userId));
        } catch (error) {
            if (error instanceof AuthError) return fail(c, error.message);
            throw error;
        }
    }

    return app;
}

export function isLoopbackRedirect(value: string): boolean {
    let url: URL;
    try {
        url = new URL(value);
    } catch {
        return false;
    }
    return (
        url.protocol === "http:" &&
        ["127.0.0.1", "[::1]", "localhost"].includes(url.hostname) &&
        url.port !== "" &&
        url.pathname === "/callback" &&
        url.search === "" &&
        url.username === "" &&
        url.password === ""
    );
}

async function pendingRequest(sql: Db, id: string): Promise<{ expires_at: Date } | undefined> {
    if (!UUID.test(id)) return;
    const [request] = await sql`
        select expires_at from auth_requests where id = ${id} and completed_at is null and expires_at > now()`;
    return request;
}

interface GitHubProfile {
    id: number;
    login: string;
    name: string | null;
    avatarUrl: string | null;
    email: string | null;
}

async function fetchGitHubProfile(
    github: { clientId: string; clientSecret: string },
    code: string,
    redirectUri: string,
): Promise<GitHubProfile> {
    const tokenResponse = await fetch("https://github.com/login/oauth/access_token", {
        method: "POST",
        headers: { Accept: "application/json", "Content-Type": "application/json" },
        body: JSON.stringify({
            client_id: github.clientId,
            client_secret: github.clientSecret,
            code,
            redirect_uri: redirectUri,
        }),
    });
    const token = (await tokenResponse.json()) as { access_token?: string; error?: string };
    if (!token.access_token) throw new Error(`token exchange failed: ${token.error ?? tokenResponse.status}`);
    const headers = {
        Authorization: `Bearer ${token.access_token}`,
        Accept: "application/vnd.github+json",
        "User-Agent": "kune",
    };
    const [userResponse, emailsResponse] = await Promise.all([
        fetch("https://api.github.com/user", { headers }),
        fetch("https://api.github.com/user/emails", { headers }),
    ]);
    if (!userResponse.ok) throw new Error(`GET /user returned ${userResponse.status}`);
    if (!emailsResponse.ok) throw new Error(`GET /user/emails returned ${emailsResponse.status}`);
    const user = (await userResponse.json()) as { id: number; login: string; name: string | null; avatar_url: string };
    const emails = (await emailsResponse.json()) as { email: string; primary: boolean; verified: boolean }[];
    return {
        id: user.id,
        login: user.login,
        name: user.name,
        avatarUrl: user.avatar_url ?? null,
        email: emails.find((entry) => entry.primary && entry.verified)?.email ?? null,
    };
}
