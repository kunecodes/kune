import type { Server, ServerWebSocket, WebSocketHandler } from "bun";

import { fromHex, isUuid, toHex } from "./bytes";
import {
    LOGIN_NONCE_LEN,
    LOGIN_REFUSED,
    LOGIN_REPLACED,
    MAX_FRAME_LEN,
    loginPayload,
    parseHeader
} from "./frame";
import { verify } from "./xeddsa";

export type RelayOptions = {
    // Lowercase hex X25519 keys of the devices that may log in.
    allowlist: Set<string>;
    loginTimeoutMs?: number;
    log?: (message: string) => void;
};

export type Connection = {
    nonce: Uint8Array;
    state: "challenged" | "verifying" | "ready";
    device?: string;
    key?: string;
    loginTimer?: ReturnType<typeof setTimeout>;
};

type Socket = ServerWebSocket<Connection>;

const LOGIN_TIMEOUT_MS = 10_000;

export function createRelay(options: RelayOptions) {
    const devices = new Map<string, Socket>();
    const log = options.log ?? ((message: string) => console.log(`[relay] ${message}`));

    function refuse(ws: Socket, reason: string) {
        log(`refused ${ws.data.key ?? "a device"}: ${reason}`);
        ws.close(LOGIN_REFUSED, reason);
    }

    async function login(ws: Socket, message: string | Buffer) {
        if (ws.data.state !== "challenged" || typeof message !== "string") {
            return refuse(ws, "expected a login");
        }
        ws.data.state = "verifying";
        let parsed: unknown;
        try {
            parsed = JSON.parse(message);
        } catch {
            return refuse(ws, "expected a login");
        }
        const { type, device_id, public_key, signature } = (parsed ?? {}) as Record<string, unknown>;
        if (
            type !== "login" ||
            typeof device_id !== "string" ||
            !isUuid(device_id) ||
            typeof public_key !== "string" ||
            typeof signature !== "string"
        ) {
            return refuse(ws, "expected a login");
        }
        const key = public_key.toLowerCase();
        ws.data.key = key;
        const keyBytes = fromHex(key, 32);
        const signatureBytes = fromHex(signature, 64);
        if (!keyBytes || !signatureBytes) {
            return refuse(ws, "malformed login");
        }
        if (!options.allowlist.has(key)) {
            return refuse(ws, "unknown key");
        }
        if (!(await verify(keyBytes, loginPayload(ws.data.nonce, device_id), signatureBytes))) {
            return refuse(ws, "bad signature");
        }
        if (ws.readyState !== WebSocket.OPEN) {
            return;
        }
        const existing = devices.get(device_id);
        if (existing && existing.data.key !== key) {
            return refuse(ws, "device ID in use by another key");
        }
        if (existing) {
            existing.close(LOGIN_REPLACED, "replaced by a new connection");
        }
        clearTimeout(ws.data.loginTimer);
        ws.data.state = "ready";
        ws.data.device = device_id;
        // Registered before the welcome, so a logged-in device is always reachable.
        devices.set(device_id, ws);
        ws.send(JSON.stringify({ type: "welcome" }));
        log(`${device_id} logged in`);
    }

    function forward(ws: Socket, frame: Buffer) {
        const header = parseHeader(frame);
        if (!header) {
            log(`${ws.data.device} sent a malformed frame`);
            ws.close(1003, "malformed frame");
            return;
        }
        if (header.from !== ws.data.device) {
            log(`${ws.data.device} sent a frame from ${header.from}; dropped`);
            return;
        }
        devices.get(header.to)?.sendBinary(frame);
    }

    const websocket: WebSocketHandler<Connection> = {
        data: {} as Connection,
        maxPayloadLength: MAX_FRAME_LEN,
        // A slow device is dropped rather than buffering for it without bound.
        backpressureLimit: 16 * 1024 * 1024,
        closeOnBackpressureLimit: true,
        idleTimeout: 120,
        sendPings: true,
        open(ws) {
            ws.send(JSON.stringify({ type: "challenge", nonce: toHex(ws.data.nonce) }));
            ws.data.loginTimer = setTimeout(
                () => refuse(ws, "login timed out"),
                options.loginTimeoutMs ?? LOGIN_TIMEOUT_MS
            );
        },
        async message(ws, message) {
            if (ws.data.state !== "ready") {
                return login(ws, message);
            }
            if (typeof message !== "string") {
                forward(ws, message);
            }
        },
        close(ws) {
            clearTimeout(ws.data.loginTimer);
            const device = ws.data.device;
            if (device !== undefined && devices.get(device) === ws) {
                devices.delete(device);
                log(`${device} disconnected`);
            }
        }
    };

    function upgrade(request: Request, server: Server<Connection>): Response | undefined {
        const nonce = crypto.getRandomValues(new Uint8Array(LOGIN_NONCE_LEN));
        if (server.upgrade(request, { data: { nonce, state: "challenged" } })) {
            return undefined;
        }
        return new Response("expected a WebSocket upgrade", { status: 426 });
    }

    return {
        upgrade,
        websocket,
        isConnected: (device: string) => devices.has(device)
    };
}
