import type { Server, ServerWebSocket, WebSocketHandler } from "bun";
import { authenticate, type RevokedKey } from "../auth/accounts.ts";
import type { Db } from "../db.ts";
import { activeDevices, type DeviceRow } from "../devices/api.ts";
import { HANDSHAKE, type FrameHeader, MAX_FRAME, parseHeader, stampSender, SUBPROTOCOL } from "./frames.ts";
import { DEFAULT_LIMITS, type Limits, TokenBucket } from "./limits.ts";
import { Registry } from "./registry.ts";

export const CLOSE = {
    serverRestart: 1001,
    signedOut: 4401,
    deviceRemoved: 4403,
    superseded: 4409,
    frameRejected: 4413,
    rateLimited: 4429,
} as const;

const REVALIDATE_MS = 5 * 60 * 1000;
const RETRY_AFTER_MS = 5_000;

interface SocketData {
    userId: string;
    deviceId: string;
    sessionId: string;
    epoch: number;
    acceptsRemote: boolean;
    bytes: TokenBucket;
    frames: TokenBucket;
    // By the device they're for, only while it's connected: the sender can make up any ID.
    handshakes: Map<string, TokenBucket>;
}

type Socket = ServerWebSocket<SocketData>;

export interface Relay {
    upgrade(request: Request, server: unknown): Promise<Response>;
    websocket: WebSocketHandler<SocketData>;
    isOnline(userId: string, deviceId: string): boolean;
    deviceChanged(userId: string, device: DeviceRow): void;
    deviceRemoved(userId: string, key: RevokedKey): void;
    signedIn(userId: string, deviceId: string, replaced: RevokedKey | null): Promise<void>;
    sessionEnded(sessionId: string): void;
    accountDeleted(userId: string): void;
    close(): void;
}

export function createRelay(sql: Db, options: { limits?: Partial<Limits>; revalidateMs?: number } = {}): Relay {
    const limits = { ...DEFAULT_LIMITS, ...options.limits };
    const registry = new Registry<Socket>();
    const budgets = new Map<string, TokenBucket>();
    // The devices of accounts with a socket, so a frame never needs the database.
    const directories = new Map<string, Set<string>>();
    // Epochs only go up, also across restarts, so a peer always sees a new socket as new.
    let lastEpoch = Date.now();

    const send = (socket: Socket, message: object) => socket.send(JSON.stringify(message));
    const broadcast = (userId: string, message: object, except?: Socket) => {
        for (const socket of registry.account(userId)) if (socket !== except) send(socket, message);
    };
    const entry = (userId: string, row: DeviceRow) => ({
        id: row.id,
        name: row.name,
        platform: row.platform,
        version: row.version,
        public_key: row.public_key,
        created_at: row.created_at.getTime(),
        last_seen_at: row.last_seen_at.getTime(),
        accepts_remote: row.accepts_remote,
        online: registry.get(userId, row.id) !== undefined,
    });
    const presence = (socket: Socket, online: boolean) =>
        broadcast(
            socket.data.userId,
            {
                type: "presence",
                device_id: socket.data.deviceId,
                online,
                epoch: socket.data.epoch,
                accepts_remote: socket.data.acceptsRemote,
            },
            socket,
        );
    const touch = (userId: string, deviceId: string) =>
        sql`update devices set last_seen_at = now() where user_id = ${userId} and id = ${deviceId}`.catch((error) =>
            console.error("[relay] last_seen_at:", error),
        );
    const closeDevice = (userId: string, deviceId: string, code: number, reason: string) =>
        registry.get(userId, deviceId)?.close(code, reason);

    function undeliverable(socket: Socket, header: FrameHeader) {
        const { userId, deviceId } = socket.data;
        const known = header.peer !== deviceId && directories.get(userId)?.has(header.peer);
        const reason = known ? "offline" : "unknown_device";
        send(socket, { type: "undeliverable", peer: header.peer, channel: header.channel, reason });
    }

    function route(socket: Socket, frame: Buffer) {
        const { userId, deviceId } = socket.data;
        let budget = budgets.get(userId);
        if (!budget) budgets.set(userId, (budget = new TokenBucket(limits.accountBytesPerSecond, limits.accountBurstBytes)));
        if (!socket.data.frames.take(1) || !socket.data.bytes.take(frame.length) || !budget.take(frame.length)) {
            socket.close(CLOSE.rateLimited, "rate limited");
            return;
        }
        const header = parseHeader(frame);
        if (!header) {
            socket.close(CLOSE.frameRejected, "bad frame");
            return;
        }
        const target = header.peer === deviceId ? undefined : registry.get(userId, header.peer);
        if (!target) {
            undeliverable(socket, header);
            return;
        }
        if (header.kind === HANDSHAKE) {
            let handshakes = socket.data.handshakes.get(header.peer);
            if (!handshakes) {
                handshakes = new TokenBucket(limits.handshakesPerMinute / 60, limits.handshakesPerMinute);
                socket.data.handshakes.set(header.peer, handshakes);
            }
            if (!handshakes.take(1)) {
                send(socket, { type: "undeliverable", peer: header.peer, channel: header.channel, reason: "busy" });
                return;
            }
        }
        if (target.getBufferedAmount() <= limits.backpressureBytes) {
            stampSender(frame, deviceId);
            if (target.send(frame) !== 0) return;
        }
        send(socket, { type: "channel_reset", peer: header.peer, channel: header.channel });
        send(target, { type: "channel_reset", peer: deviceId, channel: header.channel });
    }

    async function revalidate() {
        const sockets = [...registry.all()];
        if (sockets.length === 0) return;
        const ids = sockets.map((socket) => socket.data.sessionId);
        const valid = new Set(
            (
                await sql`
                    select s.id from sessions s join devices d on d.user_id = s.user_id and d.id = s.device_id
                    where s.id in ${sql(ids)} and s.revoked_at is null and s.refresh_expires_at > now()
                      and d.revoked_at is null`
            ).map((row: { id: string }) => row.id),
        );
        for (const socket of sockets) {
            if (!valid.has(socket.data.sessionId)) socket.close(CLOSE.signedOut, "session ended");
        }
        if (valid.size > 0) {
            await sql`
                update devices d set last_seen_at = now() from sessions s
                where s.id in ${sql([...valid])} and d.user_id = s.user_id and d.id = s.device_id`;
        }
    }

    const timer = setInterval(
        () => revalidate().catch((error) => console.error("[relay] revalidate:", error)),
        options.revalidateMs ?? REVALIDATE_MS,
    );
    timer.unref();

    return {
        async upgrade(request, server) {
            const protocols = (request.headers.get("sec-websocket-protocol") ?? "").split(",").map((p) => p.trim());
            if (!protocols.includes(SUBPROTOCOL)) {
                return Response.json({ error: "unsupported_version", error_description: `Expected ${SUBPROTOCOL}.` }, { status: 426 });
            }
            const header = request.headers.get("authorization") ?? "";
            const token = header.startsWith("Bearer ") ? header.slice(7) : "";
            const auth = token ? await authenticate(sql, token) : null;
            if (!auth) return Response.json({ error: "invalid_token", error_description: "Sign in again." }, { status: 401 });
            const userId = auth.user.id;
            const deviceId = auth.device.id;
            if (!registry.get(userId, deviceId) && registry.count(userId) >= limits.socketsPerAccount) {
                return Response.json({ error: "rate_limited", error_description: "Too many devices connected." }, { status: 429 });
            }
            const data: SocketData = {
                userId,
                deviceId,
                sessionId: auth.sessionId,
                epoch: ++lastEpoch,
                acceptsRemote: false,
                bytes: new TokenBucket(limits.socketBytesPerSecond, limits.socketBurstBytes),
                frames: new TokenBucket(limits.socketFramesPerSecond, limits.socketFramesPerSecond),
                handshakes: new Map(),
            };
            if (!(server as Server<SocketData> | undefined)?.upgrade(request, { data, headers: { "Sec-WebSocket-Protocol": SUBPROTOCOL } })) {
                return Response.json({ error: "invalid_request", error_description: "Expected a WebSocket upgrade." }, { status: 400 });
            }
            return new Response(null);
        },

        websocket: {
            maxPayloadLength: 2 * MAX_FRAME,
            idleTimeout: 60,
            sendPings: true,
            async open(socket) {
                const { userId, deviceId } = socket.data;
                const [devices, revoked] = await Promise.all([
                    activeDevices(sql, userId),
                    sql`select device_id, public_key, revoked_at from device_key_revocations where user_id = ${userId}`,
                ]);
                if (socket.readyState !== WebSocket.OPEN) return;
                const self = devices.find((device) => device.id === deviceId);
                if (!self) {
                    socket.close(CLOSE.deviceRemoved, "device removed");
                    return;
                }
                socket.data.acceptsRemote = self.accepts_remote;
                directories.set(userId, new Set(devices.map((device) => device.id)));
                registry.set(userId, deviceId, socket)?.close(CLOSE.superseded, "superseded");
                send(socket, {
                    type: "ready",
                    device_id: deviceId,
                    epoch: socket.data.epoch,
                    devices: devices.map((device) => entry(userId, device)),
                    revoked_keys: revoked.map((key: { device_id: string; public_key: string; revoked_at: Date }) => ({
                        ...key,
                        revoked_at: key.revoked_at.getTime(),
                    })),
                });
                presence(socket, true);
                touch(userId, deviceId);
            },
            message(socket, message) {
                if (typeof message === "string") return;
                if (registry.get(socket.data.userId, socket.data.deviceId) !== socket) return;
                route(socket, message);
            },
            close(socket) {
                const { userId, deviceId } = socket.data;
                if (!registry.delete(userId, deviceId, socket)) return;
                if (registry.count(userId) === 0) {
                    budgets.delete(userId);
                    directories.delete(userId);
                }
                for (const other of registry.account(userId)) other.data.handshakes.delete(deviceId);
                presence(socket, false);
                touch(userId, deviceId);
            },
        },

        isOnline: (userId, deviceId) => registry.get(userId, deviceId) !== undefined,

        deviceChanged(userId, device) {
            const socket = registry.get(userId, device.id);
            if (socket) socket.data.acceptsRemote = device.accepts_remote;
            broadcast(userId, { type: "device_updated", ...entry(userId, device) });
        },

        deviceRemoved(userId, key) {
            directories.get(userId)?.delete(key.device_id);
            closeDevice(userId, key.device_id, CLOSE.deviceRemoved, "device removed");
            broadcast(userId, { type: "device_revoked", ...key });
        },

        async signedIn(userId, deviceId, replaced) {
            directories.get(userId)?.add(deviceId);
            closeDevice(userId, deviceId, CLOSE.signedOut, "signed in again");
            if (replaced) broadcast(userId, { type: "device_revoked", ...replaced });
            const device = (await activeDevices(sql, userId)).find((row) => row.id === deviceId);
            if (device) broadcast(userId, { type: "device_updated", ...entry(userId, device) });
        },

        sessionEnded(sessionId) {
            for (const socket of [...registry.all()]) {
                if (socket.data.sessionId === sessionId) socket.close(CLOSE.signedOut, "signed out");
            }
        },

        accountDeleted(userId) {
            for (const socket of [...registry.account(userId)]) socket.close(CLOSE.signedOut, "account deleted");
        },

        close() {
            clearInterval(timer);
            for (const socket of [...registry.all()]) {
                send(socket, { type: "going_away", retry_after_ms: RETRY_AFTER_MS });
                socket.close(CLOSE.serverRestart, "server restarting");
            }
        },
    };
}
