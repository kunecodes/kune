import type { Db } from "../db.ts";
import { daysFromNow, hashToken, minutesFromNow, pkceChallenge, randomToken } from "../tokens.ts";

export const ACCESS_TTL_MINUTES = 60;
export const REFRESH_TTL_DAYS = 60;
const AUTH_CODE_TTL_MINUTES = 5;
// Longer than the app waits for a reply and between two tries.
const REFRESH_GRACE_MINUTES = 2;
const SIGN_IN_KEPT_DAYS = 1;

export interface User {
    id: string;
    email: string;
    name: string | null;
    avatar_url: string | null;
}

export interface DeviceInfo {
    id: string;
    name: string;
    public_key: string;
    platform: string;
    version: string;
}

export interface TokenResponse {
    access_token: string;
    expires_in: number;
    refresh_token: string;
    user: User;
    device: { id: string; name: string };
}

export interface RevokedKey {
    device_id: string;
    public_key: string;
    revoked_at: number;
}

export interface Authenticated {
    sessionId: string;
    user: User;
    device: { id: string; name: string };
}

export class AuthError extends Error {
    constructor(
        readonly code: "invalid_grant" | "invalid_request" | "invalid_token",
        message: string,
    ) {
        super(message);
    }
}

export async function upsertUser(
    sql: Db,
    identity: { provider: string; subject: string; email: string; name?: string | null; avatarUrl?: string | null },
): Promise<User> {
    const email = identity.email.trim().toLowerCase();
    return sql.begin(async (tx) => {
        const [linked] = await tx`
            select u.* from identities i join users u on u.id = i.user_id
            where i.provider = ${identity.provider} and i.subject = ${identity.subject}`;
        if (linked) {
            const [user] = await tx`
                update users set
                    name = coalesce(${identity.name ?? null}, name),
                    avatar_url = coalesce(${identity.avatarUrl ?? null}, avatar_url)
                where id = ${linked.id}
                returning id, email, name, avatar_url`;
            return user as User;
        }
        let [user] = await tx`select id, email, name, avatar_url from users where email = ${email}`;
        if (!user) {
            [user] = await tx`
                insert into users (id, email, name, avatar_url)
                values (${Bun.randomUUIDv7()}, ${email}, ${identity.name ?? null}, ${identity.avatarUrl ?? null})
                returning id, email, name, avatar_url`;
        }
        await tx`
            insert into identities (provider, subject, user_id)
            values (${identity.provider}, ${identity.subject}, ${user.id})`;
        return user as User;
    });
}

// Everything else about the user goes with their row; sign-in emails are only tied to the address.
export async function deleteUser(sql: Db, user: User): Promise<void> {
    await sql.begin(async (tx) => {
        await tx`delete from email_tokens where email = ${user.email}`;
        await tx`delete from users where id = ${user.id}`;
    });
}

// Their emails' addresses go with them: whoever never finished signing in has no account to delete.
// Kept longer than the limits on emails look back.
export async function deleteOldSignIns(sql: Db): Promise<void> {
    await sql`delete from auth_requests where created_at < ${daysFromNow(-SIGN_IN_KEPT_DAYS)}`;
}

export async function completeRequest(sql: Db, requestId: string, userId: string): Promise<string> {
    const [request] = await sql`
        update auth_requests set completed_at = now()
        where id = ${requestId} and completed_at is null and expires_at > now()
        returning code_challenge, redirect_uri, client_state`;
    if (!request) throw new AuthError("invalid_request", "This sign-in has expired.");
    const code = randomToken();
    await sql`
        insert into auth_codes (code_hash, user_id, code_challenge, redirect_uri, expires_at)
        values (${hashToken(code)}, ${userId}, ${request.code_challenge}, ${request.redirect_uri},
                ${minutesFromNow(AUTH_CODE_TTL_MINUTES)})`;
    const redirect = new URL(request.redirect_uri);
    redirect.searchParams.set("code", code);
    redirect.searchParams.set("state", request.client_state);
    return redirect.toString();
}

export async function exchangeCode(
    sql: Db,
    params: { code: string; codeVerifier: string; redirectUri: string; device: DeviceInfo },
): Promise<{ tokens: TokenResponse; replaced: RevokedKey | null }> {
    const [code] = await sql`
        update auth_codes set used_at = now()
        where code_hash = ${hashToken(params.code)} and used_at is null and expires_at > now()
        returning user_id, code_challenge, redirect_uri`;
    if (!code) throw new AuthError("invalid_grant", "The sign-in code is invalid or expired.");
    if (pkceChallenge(params.codeVerifier) !== code.code_challenge || params.redirectUri !== code.redirect_uri) {
        throw new AuthError("invalid_grant", "The sign-in code doesn't match this request.");
    }
    const device = params.device;
    return sql.begin(async (tx) => {
        const [known] = await tx`
            select public_key from devices where user_id = ${code.user_id} and id = ${device.id} for update`;
        let replaced: RevokedKey | null = null;
        if (known && known.public_key !== device.public_key) {
            replaced = await revokeKey(tx, code.user_id, device.id, known.public_key, "key_replaced");
        }
        const [stored] = await tx`
            insert into devices (user_id, id, name, public_key, platform, version)
            values (${code.user_id}, ${device.id}, ${device.name}, ${device.public_key}, ${device.platform},
                    ${device.version})
            on conflict (user_id, id) do update set
                name = case when devices.renamed_at is null then excluded.name else devices.name end,
                public_key = excluded.public_key,
                platform = excluded.platform,
                version = excluded.version,
                last_seen_at = now(),
                revoked_at = null
            returning name`;
        await tx`
            update sessions set revoked_at = now()
            where user_id = ${code.user_id} and device_id = ${device.id} and revoked_at is null`;
        const access = randomToken();
        const refresh = randomToken();
        await tx`
            insert into sessions (id, user_id, device_id, access_hash, access_expires_at, refresh_hash,
                                  refresh_expires_at)
            values (${Bun.randomUUIDv7()}, ${code.user_id}, ${device.id}, ${hashToken(access)},
                    ${minutesFromNow(ACCESS_TTL_MINUTES)}, ${hashToken(refresh)}, ${daysFromNow(REFRESH_TTL_DAYS)})`;
        const [user] = await tx`select id, email, name, avatar_url from users where id = ${code.user_id}`;
        const tokens = {
            access_token: access,
            expires_in: ACCESS_TTL_MINUTES * 60,
            refresh_token: refresh,
            user: user as User,
            device: { id: device.id, name: stored.name },
        };
        return { tokens, replaced };
    });
}

export async function refresh(sql: Db, refreshToken: string): Promise<TokenResponse> {
    const hash = hashToken(refreshToken);
    // Not thrown inside: that would undo ending the session.
    const tokens = await sql.begin((tx) => rotate(tx, hash));
    if (!tokens) throw new AuthError("invalid_grant", "The session has ended.");
    return tokens;
}

async function rotate(tx: Db, hash: string): Promise<TokenResponse | null> {
    let [session] = await tx`select * from sessions where refresh_hash = ${hash} for update`;
    if (!session) {
        // A replaced token. The app sends one again when the reply with the new one got lost;
        // anything but the last one, soon after, means it leaked and ends the session. That
        // includes a new one given up for a retry: then two are using the session.
        [session] = await tx`
            select * from sessions
            where previous_refresh_hash = ${hash}
               or id = (select session_id from retired_refresh_tokens where token_hash = ${hash})
            for update`;
        if (!session) return null;
        const [lost] = await tx`
            select 1 from retired_refresh_tokens
            where token_hash = ${hash} and retired_at > ${minutesFromNow(-REFRESH_GRACE_MINUTES)}`;
        if (!lost || session.previous_refresh_hash !== hash) {
            await revokeSession(tx, session.id);
            return null;
        }
    }
    const [device] = await tx`
        select name, revoked_at from devices where user_id = ${session.user_id} and id = ${session.device_id}`;
    if (session.revoked_at || device.revoked_at || session.refresh_expires_at <= new Date()) return null;
    const access = randomToken();
    const next = randomToken();
    await tx`insert into retired_refresh_tokens (token_hash, session_id) values (${session.refresh_hash}, ${session.id})`;
    await tx`delete from retired_refresh_tokens where retired_at < ${daysFromNow(-REFRESH_TTL_DAYS)}`;
    await tx`
        update sessions set
            access_hash = ${hashToken(access)},
            access_expires_at = ${minutesFromNow(ACCESS_TTL_MINUTES)},
            previous_refresh_hash = ${hash},
            refresh_hash = ${hashToken(next)},
            refresh_expires_at = ${daysFromNow(REFRESH_TTL_DAYS)}
        where id = ${session.id}`;
    await tx`update devices set last_seen_at = now() where user_id = ${session.user_id} and id = ${session.device_id}`;
    const [user] = await tx`select id, email, name, avatar_url from users where id = ${session.user_id}`;
    return {
        access_token: access,
        expires_in: ACCESS_TTL_MINUTES * 60,
        refresh_token: next,
        user: user as User,
        device: { id: session.device_id, name: device.name },
    };
}

export async function authenticate(sql: Db, accessToken: string): Promise<Authenticated | null> {
    const [row] = await sql`
        select s.id as session_id, u.id, u.email, u.name, u.avatar_url, d.id as device_id, d.name as device_name
        from sessions s
        join users u on u.id = s.user_id
        join devices d on d.user_id = s.user_id and d.id = s.device_id
        where s.access_hash = ${hashToken(accessToken)} and s.revoked_at is null and s.access_expires_at > now()
          and d.revoked_at is null`;
    if (!row) return null;
    return {
        sessionId: row.session_id,
        user: { id: row.id, email: row.email, name: row.name, avatar_url: row.avatar_url },
        device: { id: row.device_id, name: row.device_name },
    };
}

// A key revoked again (it came back and went) gets the new time, so trust given in between ends too.
export async function revokeKey(
    sql: Db,
    userId: string,
    deviceId: string,
    publicKey: string,
    reason: "removed" | "key_replaced",
): Promise<RevokedKey> {
    const [row] = await sql`
        insert into device_key_revocations (user_id, device_id, public_key, reason)
        values (${userId}, ${deviceId}, ${publicKey}, ${reason})
        on conflict (user_id, device_id, public_key) do update set reason = excluded.reason, revoked_at = now()
        returning revoked_at`;
    return { device_id: deviceId, public_key: publicKey, revoked_at: row.revoked_at.getTime() };
}

export async function revokeSession(sql: Db, sessionId: string): Promise<void> {
    await sql`update sessions set revoked_at = now() where id = ${sessionId} and revoked_at is null`;
}
