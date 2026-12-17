import type { Server, ServerWebSocket, WebSocketHandler } from "bun";
import { authenticate } from "./auth/accounts.ts";
import type { Db } from "./db.ts";

// The frame header from `protocol::relay`: version, kind, to, from, channel.
export const RELAY_VERSION = 1;
export const HEADER_LEN = 2 + 16 + 16 + 4;
const NOISE_MAX_MESSAGE = 65_535;
const MAX_FRAME = HEADER_LEN + NOISE_MAX_MESSAGE;
const MAX_CONTROL = 1024;

export const CLOSE_REPLACED = 4000;
export const CLOSE_SIGNED_OUT = 4001;
export const CLOSE_BEHIND = 4002;
// Past this much unsent data a device is cut off. Bun would otherwise drop frames, and a
// channel's Noise session can't survive a missing one.
const SEND_BUFFER_LIMIT = 16 * 1024 * 1024;

let connections = 0;

export interface RelaySocket {
    userId: string;
    deviceId: string;
    deviceBytes: Uint8Array;
    accepting: boolean;
    // New for every connection, so peers can tell a device came back without its channels.
    connection: number;
}

export interface Presence {
    online: boolean;
    accepting: boolean;
}

type Socket = ServerWebSocket<RelaySocket>;

// One process holds every connection: devices of an account only reach each other when they're
// connected to the same server.
export class Relay {
    private readonly users = new Map<string, Map<string, Socket>>();

    constructor(private readonly sql: Db) {}

    async upgrade(request: Request, server: Server<RelaySocket>): Promise<Response | undefined> {
        const header = request.headers.get("Authorization") ?? "";
        const token = header.startsWith("Bearer ") ? header.slice(7) : "";
        const auth = token ? await authenticate(this.sql, token) : null;
        if (!auth) return Response.json({ error: "invalid_token", error_description: "Sign in again." }, { status: 401 });
        const data: RelaySocket = {
            userId: auth.user.id,
            deviceId: auth.device.id,
            deviceBytes: uuidBytes(auth.device.id),
            accepting: false,
            connection: ++connections,
        };
        if (server.upgrade(request, { data })) return undefined;
        return Response.json({ error: "invalid_request", error_description: "Expected a WebSocket upgrade." }, { status: 400 });
    }

    presence(userId: string, deviceId: string): Presence {
        const socket = this.users.get(userId)?.get(deviceId);
        return { online: socket !== undefined, accepting: socket?.data.accepting ?? false };
    }

    disconnect(userId: string, deviceId: string) {
        this.users.get(userId)?.get(deviceId)?.close(CLOSE_SIGNED_OUT, "signed out");
    }

    readonly websocket: WebSocketHandler<RelaySocket> = {
        maxPayloadLength: MAX_FRAME,
        idleTimeout: 120,
        sendPings: true,
        perMessageDeflate: false,
        backpressureLimit: SEND_BUFFER_LIMIT,
        closeOnBackpressureLimit: true,
        open: (socket) => {
            const { userId, deviceId } = socket.data;
            let devices = this.users.get(userId);
            if (!devices) {
                devices = new Map();
                this.users.set(userId, devices);
            }
            // Store the new socket first: closing the old one runs its close handler right away.
            const replaced = devices.get(deviceId);
            devices.set(deviceId, socket);
            replaced?.close(CLOSE_REPLACED, "connected again");
            const peers = [...devices.values()]
                .filter((peer) => peer !== socket)
                .map((peer) => ({
                    device_id: peer.data.deviceId,
                    accepting: peer.data.accepting,
                    connection: peer.data.connection,
                }));
            send(socket, { type: "ready", device_id: deviceId, peers });
            this.announce(socket, true);
        },
        message: (socket, message) => {
            if (typeof message === "string") this.control(socket, message);
            else this.forward(socket, message);
        },
        close: (socket) => {
            const devices = this.users.get(socket.data.userId);
            if (devices?.get(socket.data.deviceId) !== socket) return;
            devices.delete(socket.data.deviceId);
            if (devices.size === 0) this.users.delete(socket.data.userId);
            this.announce(socket, false);
        },
    };

    private control(socket: Socket, text: string) {
        if (text.length > MAX_CONTROL) return;
        let message: any;
        try {
            message = JSON.parse(text);
        } catch {
            return;
        }
        if (message?.type === "status" && typeof message.accepting === "boolean") {
            if (socket.data.accepting === message.accepting) return;
            socket.data.accepting = message.accepting;
            this.announce(socket, true);
        }
    }

    private forward(socket: Socket, frame: Buffer) {
        if (frame.length < HEADER_LEN || frame[0] !== RELAY_VERSION) return;
        if (!sameBytes(frame.subarray(18, 34), socket.data.deviceBytes)) return;
        const to = bytesUuid(frame.subarray(2, 18));
        const target = to === socket.data.deviceId ? undefined : this.users.get(socket.data.userId)?.get(to);
        if (!target) {
            const channel = frame.readUInt32BE(34);
            send(socket, { type: "undeliverable", device_id: to, channel });
            return;
        }
        // 0 means Bun dropped it: the target's channels can't go on without it.
        if (target.sendBinary(frame) === 0) target.close(CLOSE_BEHIND, "fell behind");
    }

    private announce(socket: Socket, online: boolean) {
        const devices = this.users.get(socket.data.userId);
        if (!devices) return;
        const presence = {
            type: "presence",
            device_id: socket.data.deviceId,
            online,
            accepting: online && socket.data.accepting,
            connection: socket.data.connection,
        };
        for (const peer of devices.values()) {
            if (peer !== socket) send(peer, presence);
        }
    }
}

function send(socket: Socket, message: unknown) {
    socket.sendText(JSON.stringify(message));
}

export function uuidBytes(id: string): Uint8Array {
    return Uint8Array.from(Buffer.from(id.replaceAll("-", ""), "hex"));
}

export function bytesUuid(bytes: Uint8Array): string {
    const hex = Buffer.from(bytes).toString("hex");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function sameBytes(a: Uint8Array, b: Uint8Array) {
    return a.length === b.length && a.every((byte, i) => byte === b[i]);
}
