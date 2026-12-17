import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { serve } from "../src/app.ts";
import { CLOSE_BEHIND, HEADER_LEN, Relay, uuidBytes } from "../src/relay.ts";
import { api, app, device, relay, signIn } from "./support.ts";

let server: ReturnType<typeof Bun.serve>;

beforeAll(() => {
    server = Bun.serve({ port: 0, ...serve(app, relay) });
});

afterAll(() => server.stop(true));

// A test device on the relay: control messages and frames land in queues to wait on.
class Peer {
    readonly controls: any[] = [];
    readonly frames: Uint8Array[] = [];
    private waiters: (() => void)[] = [];
    closed: { code: number } | null = null;

    private constructor(readonly socket: WebSocket) {
        socket.binaryType = "arraybuffer";
        socket.onmessage = (event) => {
            if (typeof event.data === "string") this.controls.push(JSON.parse(event.data));
            else this.frames.push(new Uint8Array(event.data as ArrayBuffer));
            this.wake();
        };
        socket.onclose = (event) => {
            this.closed = { code: event.code };
            this.wake();
        };
    }

    static async open(token: string): Promise<Peer> {
        const socket = new WebSocket(`ws://localhost:${server.port}/relay`, {
            headers: { Authorization: `Bearer ${token}` },
        } as any);
        const peer = new Peer(socket);
        await new Promise<void>((resolve, reject) => {
            socket.onopen = () => resolve();
            socket.onerror = () => reject(new Error("couldn't connect"));
        });
        return peer;
    }

    async until<T>(check: () => T | undefined): Promise<T> {
        const deadline = Date.now() + 2000;
        for (;;) {
            const value = check();
            if (value !== undefined) return value;
            if (Date.now() > deadline) throw new Error("timed out");
            await new Promise<void>((resolve) => {
                this.waiters.push(resolve);
                setTimeout(resolve, 50);
            });
        }
    }

    control(type: string, where: (message: any) => boolean = () => true) {
        return this.until(() => this.controls.find((message) => message.type === type && where(message)));
    }

    private wake() {
        for (const waiter of this.waiters.splice(0)) waiter();
    }
}

function frame(to: string, from: string, channel: number, payload: number[]) {
    const bytes = new Uint8Array(HEADER_LEN + payload.length);
    bytes[0] = 1;
    bytes[1] = 3;
    bytes.set(uuidBytes(to), 2);
    bytes.set(uuidBytes(from), 18);
    new DataView(bytes.buffer).setUint32(34, channel);
    bytes.set(payload, HEADER_LEN);
    return bytes;
}

const A = "01930000-0000-7000-8000-0000000000c1";
const B = "01930000-0000-7000-8000-0000000000c2";
const C = "01930000-0000-7000-8000-0000000000c3";

describe("relay", () => {
    test("needs a valid access token", async () => {
        const response = await fetch(`http://localhost:${server.port}/relay`, {
            headers: { Upgrade: "websocket", Connection: "Upgrade", Authorization: "Bearer nope" },
        });
        expect(response.status).toBe(401);
    });

    test("forwards frames between an account's devices and reports presence", async () => {
        const a = await signIn("relay@example.com", device({ id: A, name: "A" }));
        const b = await signIn("relay@example.com", device({ id: B, name: "B" }));
        const pa = await Peer.open(a.access_token);
        expect((await pa.control("ready")).peers).toEqual([]);

        const pb = await Peer.open(b.access_token);
        const [peerA] = (await pb.control("ready")).peers;
        expect(peerA).toEqual({ device_id: A, accepting: false, connection: expect.any(Number) });
        const online = await pa.control("presence", (m) => m.device_id === B && m.online);
        expect(online.connection).toBeGreaterThan(peerA.connection);

        pb.socket.send(JSON.stringify({ type: "status", accepting: true }));
        await pa.control("presence", (m) => m.device_id === B && m.accepting);
        const listed = (await (await api(a.access_token, "GET", "/api/devices")).json()) as any;
        const entry = listed.devices.find((d: any) => d.id === B);
        expect([entry.online, entry.accepting, entry.public_key]).toEqual([true, true, "ab".repeat(32)]);

        const sent = frame(B, A, 0x80000005, [1, 2, 3]);
        pa.socket.send(sent);
        const received = await pb.until(() => pb.frames[0]);
        expect([...received]).toEqual([...sent]);

        // A forged sender is dropped, and a device that isn't online is reported back.
        pa.socket.send(frame(B, C, 1, [9]));
        pa.socket.send(frame(C, A, 42, []));
        expect(await pa.control("undeliverable")).toEqual({ type: "undeliverable", device_id: C, channel: 42 });
        expect(pb.frames).toHaveLength(1);

        // B connecting again shows up as a new connection, so A drops B's old channels.
        const again = await Peer.open(b.access_token);
        await pa.control("presence", (m) => m.device_id === B && m.online && m.connection > online.connection);
        again.socket.close();
        await pa.control("presence", (m) => m.device_id === B && !m.online);
        pa.socket.close();
    });

    test("a device whose frames Bun drops is cut off", () => {
        // Bun drops a send past the backpressure limit (`sendBinary` returns 0); real sockets
        // can't be made to fill up reliably, so these stand in for them.
        const local = new Relay(null as any);
        const fake = (deviceId: string, sendBinary: () => number) => {
            const socket = {
                data: { userId: "u", deviceId, deviceBytes: uuidBytes(deviceId), accepting: true, connection: 1 },
                sent: [] as string[],
                closed: null as number | null,
                sendText(text: string) {
                    this.sent.push(text);
                },
                sendBinary,
                close(code: number) {
                    this.closed = code;
                },
            };
            return socket;
        };
        const a = fake(A, () => 1);
        const b = fake(B, () => 0);
        local.websocket.open!(a as any);
        local.websocket.open!(b as any);
        local.websocket.message!(a as any, Buffer.from(frame(B, A, 1, [1])));
        expect(b.closed).toBe(CLOSE_BEHIND);
        expect(a.closed).toBeNull();
    });

    test("other accounts' devices are unreachable", async () => {
        const mine = await signIn("relay-mine@example.com", device({ id: A }));
        const theirs = await signIn("relay-theirs@example.com", device({ id: B }));
        const pm = await Peer.open(mine.access_token);
        const pt = await Peer.open(theirs.access_token);
        expect((await pt.control("ready")).peers).toEqual([]);
        pm.socket.send(frame(B, A, 1, [1]));
        await pm.control("undeliverable");
        expect(pt.frames).toHaveLength(0);
        pm.socket.close();
        pt.socket.close();
    });

    test("signing a device out closes its connection", async () => {
        const a = await signIn("relay-revoke@example.com", device({ id: A }));
        const b = await signIn("relay-revoke@example.com", device({ id: B }));
        const pb = await Peer.open(b.access_token);
        await api(a.access_token, "DELETE", `/api/devices/${B}`);
        expect((await pb.until(() => pb.closed ?? undefined)).code).toBe(4001);

        const pa = await Peer.open(a.access_token);
        const again = await Peer.open(a.access_token);
        expect((await pa.until(() => pa.closed ?? undefined)).code).toBe(4000);
        await api(a.access_token, "POST", "/api/auth/logout");
        expect((await again.until(() => again.closed ?? undefined)).code).toBe(4001);
    });
});
