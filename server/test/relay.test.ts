import { afterAll, describe, expect, test } from "bun:test";
import { createApp } from "../src/app.ts";
import { loadConfig } from "../src/config.ts";
import { SUBPROTOCOL } from "../src/relay/frames.ts";
import { createRelay } from "../src/relay/relay.ts";
import { testApp } from "./support.ts";

const KIB = 1024;
const { sql, relay, app, signIn } = testApp({
    limits: {
        socketBytesPerSecond: 64 * KIB,
        socketBurstBytes: 256 * KIB,
        accountBytesPerSecond: 64 * KIB,
        accountBurstBytes: 384 * KIB,
        handshakesPerMinute: 3,
        socketsPerAccount: 3,
    },
    revalidateMs: 100,
});
const server = Bun.serve({ port: 0, fetch: app.fetch, websocket: relay.websocket });

afterAll(() => server.stop(true));

const A = "01930000-0000-7000-8000-0000000000a1";
const B = "01930000-0000-7000-8000-0000000000b2";
const C = "01930000-0000-7000-8000-0000000000c3";

interface Peer {
    ws: WebSocket;
    ready: any;
    next(match?: (message: any) => boolean, timeoutMs?: number): Promise<any>;
    control(type: string): Promise<any>;
    frame(): Promise<Uint8Array>;
    closed: Promise<{ code: number; reason: string }>;
    inbox: unknown[];
}

async function connect(token: string, port = server.port): Promise<Peer> {
    const ws = new WebSocket(`ws://localhost:${port}/relay/v1`, {
        headers: { Authorization: `Bearer ${token}` },
        protocols: [SUBPROTOCOL],
    } as any);
    ws.binaryType = "arraybuffer";
    const inbox: unknown[] = [];
    ws.onmessage = (event) =>
        inbox.push(typeof event.data === "string" ? JSON.parse(event.data) : new Uint8Array(event.data));
    const closed = new Promise<{ code: number; reason: string }>((resolve) => {
        ws.onclose = (event) => resolve({ code: event.code, reason: event.reason });
    });
    async function next(match: (message: any) => boolean = () => true, timeoutMs = 2_000): Promise<any> {
        const deadline = Date.now() + timeoutMs;
        for (;;) {
            const index = inbox.findIndex(match);
            if (index >= 0) return inbox.splice(index, 1)[0];
            if (Date.now() > deadline) throw new Error(`timed out; inbox: ${JSON.stringify(inbox)}`);
            await Bun.sleep(5);
        }
    }
    const ready = await next((message) => message?.type === "ready");
    return {
        ws,
        ready,
        next,
        control: (type) => next((message) => message?.type === type),
        frame: () => next((message) => message instanceof Uint8Array),
        closed,
        inbox,
    };
}

function frame(
    peer: string,
    { kind = 3, channel = "00ff000000000001", payload = [1, 2, 3], flags = 1, version = 2, reserved = 0 } = {},
    size = payload.length,
) {
    const bytes = new Uint8Array(28 + size);
    bytes.set([version, kind, flags, reserved]);
    bytes.set(Buffer.from(peer.replaceAll("-", ""), "hex"), 4);
    bytes.set(Buffer.from(channel, "hex"), 20);
    bytes.set(payload.slice(0, size), 28);
    return bytes;
}

const peerOf = (bytes: Uint8Array) => {
    const hex = Buffer.from(bytes.subarray(4, 20)).toString("hex");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
};

async function quiet(peer: Peer) {
    await Bun.sleep(100);
    expect(peer.inbox).toEqual([]);
}

describe("relay", () => {
    test("connecting needs the relay version and a session", async () => {
        const { token } = await signIn("upgrade@example.com", A);
        const upgrade = (headers: Record<string, string>) => app.request("/relay/v1", { headers });

        expect((await upgrade({ Authorization: `Bearer ${token}` })).status).toBe(426);
        expect((await upgrade({ Authorization: `Bearer ${token}`, "Sec-WebSocket-Protocol": "kune-relay.1" })).status).toBe(426);
        expect((await upgrade({ "Sec-WebSocket-Protocol": SUBPROTOCOL })).status).toBe(401);
        expect((await upgrade({ Authorization: "Bearer nope", "Sec-WebSocket-Protocol": SUBPROTOCOL })).status).toBe(401);
        expect((await upgrade({ Authorization: `Bearer ${token}`, "Sec-WebSocket-Protocol": SUBPROTOCOL })).status).toBe(400);
    });

    test("frames go between an account's devices, stamped with the sender", async () => {
        const a = await signIn("route@example.com", A, { name: "Laptop" });
        const b = await signIn("route@example.com", B, { name: "Gaming PC", public_key: "01".repeat(32) });
        const laptop = await connect(a.token);
        expect(laptop.ready.device_id).toBe(A);
        expect(laptop.ready.devices.map((d: any) => [d.id, d.name, d.online])).toEqual([
            [A, "Laptop", true],
            [B, "Gaming PC", false],
        ]);
        expect(typeof laptop.ready.devices[1].created_at).toBe("number");

        const pc = await connect(b.token);
        const online = await laptop.control("presence");
        expect(online).toEqual({ type: "presence", device_id: B, online: true, epoch: pc.ready.epoch, accepts_remote: false });

        laptop.ws.send(frame(B, { kind: 1, payload: [9, 8, 7] }));
        const delivered = await pc.frame();
        expect(peerOf(delivered)).toBe(A);
        expect([...delivered.subarray(0, 4)]).toEqual([2, 1, 1, 0]);
        expect(Buffer.from(delivered.subarray(20, 28)).toString("hex")).toBe("00ff000000000001");
        expect([...delivered.subarray(28)]).toEqual([9, 8, 7]);

        pc.ws.send(frame(A, { flags: 0 }));
        expect(peerOf(await laptop.frame())).toBe(B);

        const response = await app.request("/api/devices", { headers: { Authorization: `Bearer ${a.token}` } });
        expect(((await response.json()) as any).devices.map((d: any) => d.online)).toEqual([true, true]);

        pc.ws.close();
        expect(await laptop.control("presence")).toMatchObject({ device_id: B, online: false, epoch: pc.ready.epoch });
        laptop.ws.close();
    });

    test("a device that isn't connected is offline, one outside the account unknown", async () => {
        const a = await signIn("reach@example.com", A);
        await signIn("reach@example.com", B);
        await signIn("elsewhere@example.com", C);
        const laptop = await connect(a.token);

        laptop.ws.send(frame(B));
        expect(await laptop.control("undeliverable")).toEqual({ type: "undeliverable", peer: B, channel: "00ff000000000001", reason: "offline" });
        laptop.ws.send(frame(C));
        expect((await laptop.control("undeliverable")).reason).toBe("unknown_device");
        laptop.ws.send(frame(A));
        expect((await laptop.control("undeliverable")).reason).toBe("unknown_device");
        laptop.ws.close();
    });

    test("the same device ID in another account never gets the frames", async () => {
        const mine = await signIn("twin-one@example.com", A);
        const myPc = await signIn("twin-one@example.com", B);
        const theirPc = await signIn("twin-two@example.com", B);
        const laptop = await connect(mine.token);
        const pc = await connect(myPc.token);
        const impostor = await connect(theirPc.token);

        laptop.ws.send(frame(B));
        expect(peerOf(await pc.frame())).toBe(A);
        await quiet(impostor);
        for (const peer of [laptop, pc, impostor]) peer.ws.close();
    });

    test("a malformed frame closes the socket", async () => {
        const { token } = await signIn("malformed@example.com", A);
        await signIn("malformed@example.com", B);
        const bad = [
            frame(B, { version: 1 }),
            frame(B, { kind: 5 }),
            frame(B, { flags: 2 }),
            frame(B, { reserved: 1 }),
            frame(B).subarray(0, 27),
            frame(B, {}, 65_536),
        ];
        for (const bytes of bad) {
            const peer = await connect(token);
            peer.ws.send(bytes);
            expect((await peer.closed).code).toBe(4413);
        }
    });

    test("a new socket for a device replaces the old one", async () => {
        const a = await signIn("supersede@example.com", A);
        const b = await signIn("supersede@example.com", B);
        const pc = await connect(b.token);
        const first = await connect(a.token);
        expect((await pc.control("presence")).epoch).toBe(first.ready.epoch);

        const second = await connect(a.token);
        expect((await first.closed).code).toBe(4409);
        expect(second.ready.epoch).toBeGreaterThan(first.ready.epoch);
        expect(await pc.control("presence")).toMatchObject({ device_id: A, online: true, epoch: second.ready.epoch });

        pc.ws.send(frame(A));
        expect(peerOf(await second.frame())).toBe(B);
        second.ws.close();
        pc.ws.close();
    });

    test("signing out, signing in again and removal close the socket", async () => {
        const a = await signIn("kick@example.com", A);
        const b = await signIn("kick@example.com", B, { public_key: "02".repeat(32) });
        const laptop = await connect(a.token);
        const pc = await connect(b.token);

        await app.request("/api/auth/logout", { method: "POST", headers: { Authorization: `Bearer ${b.token}` } });
        expect((await pc.closed).code).toBe(4401);

        const again = await signIn("kick@example.com", B, { public_key: "02".repeat(32) });
        expect(await laptop.control("device_updated")).toMatchObject({ id: B, public_key: "02".repeat(32), online: false });
        const pc2 = await connect(again.token);
        await signIn("kick@example.com", B, { public_key: "02".repeat(32) });
        expect((await pc2.closed).code).toBe(4401);

        const pc3 = await connect((await signIn("kick@example.com", B, { public_key: "02".repeat(32) })).token);
        const removed = await app.request(`/api/devices/${B}`, { method: "DELETE", headers: { Authorization: `Bearer ${a.token}` } });
        expect(removed.status).toBe(204);
        expect((await pc3.closed).code).toBe(4403);
        expect(await laptop.control("device_revoked")).toMatchObject({ device_id: B, public_key: "02".repeat(32) });
        laptop.ws.close();
    });

    test("deleting the account closes all its sockets and no others", async () => {
        const a = await signIn("gone@example.com", A);
        const b = await signIn("gone@example.com", B);
        const other = await signIn("stays@example.com", C);
        const [laptop, pc, stranger] = [await connect(a.token), await connect(b.token), await connect(other.token)];

        const deleted = await app.request("/api/me", { method: "DELETE", headers: { Authorization: `Bearer ${a.token}` } });
        expect(deleted.status).toBe(204);
        expect((await laptop.closed).code).toBe(4401);
        expect((await pc.closed).code).toBe(4401);
        await quiet(stranger);
        stranger.ws.close();
    });

    test("revoked keys come with ready, and a replaced key is announced", async () => {
        const a = await signIn("keys@example.com", A);
        await signIn("keys@example.com", B, { public_key: "03".repeat(32) });
        const laptop = await connect(a.token);
        expect(laptop.ready.revoked_keys).toEqual([]);

        const before = Date.now();
        await signIn("keys@example.com", B, { public_key: "04".repeat(32) });
        const revoked = await laptop.control("device_revoked");
        expect(revoked).toMatchObject({ device_id: B, public_key: "03".repeat(32) });
        expect(revoked.revoked_at).toBeGreaterThanOrEqual(before - 1_000);
        laptop.ws.close();

        const later = await connect(a.token);
        expect(later.ready.revoked_keys).toEqual([{ device_id: B, public_key: "03".repeat(32), revoked_at: revoked.revoked_at }]);
        later.ws.close();
    });

    test("renaming and accepting connections reach the account's sockets", async () => {
        const a = await signIn("updates@example.com", A);
        const b = await signIn("updates@example.com", B);
        const laptop = await connect(a.token);
        const pc = await connect(b.token);
        await laptop.control("presence");

        const patch = (token: string, id: string, body: object) =>
            app.request(`/api/devices/${id}`, {
                method: "PATCH",
                headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
                body: JSON.stringify(body),
            });
        await patch(b.token, B, { accepts_remote: true });
        expect(await laptop.control("device_updated")).toMatchObject({ id: B, accepts_remote: true, online: true });
        await patch(a.token, B, { name: "Gaming PC" });
        expect(await pc.next((m) => m?.type === "device_updated" && m.name === "Gaming PC")).toMatchObject({ id: B, online: true });

        pc.ws.close();
        expect(await laptop.control("presence")).toMatchObject({ device_id: B, online: false, accepts_remote: true });
        laptop.ws.close();
    });

    test("connecting and leaving mark the device as seen", async () => {
        const a = await signIn("seen@example.com", A);
        const old = new Date("2020-01-01T00:00:00Z");
        await sql`update devices set last_seen_at = ${old} where id = ${A} and user_id = ${a.userId}`;
        const laptop = await connect(a.token);
        await Bun.sleep(50);
        const [row] = await sql`select last_seen_at from devices where id = ${A} and user_id = ${a.userId}`;
        expect(row.last_seen_at.getTime()).toBeGreaterThan(old.getTime());
        laptop.ws.close();
    });

    test("a session ended behind the relay's back is noticed", async () => {
        const a = await signIn("revalidate@example.com", A);
        const laptop = await connect(a.token);
        await sql`update sessions set revoked_at = now() where user_id = ${a.userId}`;
        expect((await laptop.closed).code).toBe(4401);
    });

    test("too many handshakes to one device are refused for a while", async () => {
        const a = await signIn("handshakes@example.com", A);
        const b = await signIn("handshakes@example.com", B);
        const laptop = await connect(a.token);
        const pc = await connect(b.token);
        for (let i = 0; i < 3; i++) laptop.ws.send(frame(B, { kind: 1 }));
        for (let i = 0; i < 3; i++) await pc.frame();
        laptop.ws.send(frame(B, { kind: 1 }));
        expect((await laptop.control("undeliverable")).reason).toBe("busy");
        laptop.ws.send(frame(B, { kind: 2 }));
        await pc.frame();
        laptop.ws.close();
        pc.ws.close();
    });

    test("frames to devices that aren't there leave nothing behind and ask no database", async () => {
        const a = await signIn("absent@example.com", A);
        await signIn("absent@example.com", B);
        const laptop = await connect(a.token);
        const reasons = async (peer: string) => {
            for (let i = 0; i < 5; i++) laptop.ws.send(frame(peer, { kind: 1 }));
            const found = new Set<string>();
            for (let i = 0; i < 5; i++) found.add((await laptop.control("undeliverable")).reason);
            return [...found];
        };
        // Never "busy": no handshakes are counted for them.
        expect(await reasons("01930000-0000-7000-8000-00000000dead")).toEqual(["unknown_device"]);
        await sql`delete from devices where id = ${B} and user_id = ${a.userId}`;
        expect(await reasons(B)).toEqual(["offline"]);

        await signIn("absent@example.com", C, { public_key: "05".repeat(32) });
        expect(await reasons(C)).toEqual(["offline"]);
        await app.request(`/api/devices/${C}`, { method: "DELETE", headers: { Authorization: `Bearer ${a.token}` } });
        expect(await reasons(C)).toEqual(["unknown_device"]);
        laptop.ws.close();
    });

    test("a socket sending too much is closed", async () => {
        const a = await signIn("flood@example.com", A);
        await signIn("flood@example.com", B);
        const laptop = await connect(a.token);
        for (let i = 0; i < 5; i++) laptop.ws.send(frame(B, {}, 60 * KIB));
        expect((await laptop.closed).code).toBe(4429);
    });

    test("an account's devices share one budget", async () => {
        const a = await signIn("budget@example.com", A);
        const b = await signIn("budget@example.com", B);
        const c = await signIn("budget@example.com", C);
        const laptop = await connect(a.token);
        const pc = await connect(b.token);
        for (let i = 0; i < 3; i++) laptop.ws.send(frame(C, {}, 60 * KIB));
        for (let i = 0; i < 3; i++) await laptop.control("undeliverable");
        for (let i = 0; i < 4; i++) pc.ws.send(frame(C, {}, 60 * KIB));
        expect((await pc.closed).code).toBe(4429);

        const third = await connect(c.token);
        const fourth = await signIn("budget@example.com", "01930000-0000-7000-8000-0000000000d4");
        const refused = await app.request("/relay/v1", {
            headers: { Authorization: `Bearer ${fourth.token}`, "Sec-WebSocket-Protocol": SUBPROTOCOL },
        });
        expect(refused.status).toBe(400);
        const pc2 = await connect(b.token);
        const full = await app.request("/relay/v1", {
            headers: { Authorization: `Bearer ${fourth.token}`, "Sec-WebSocket-Protocol": SUBPROTOCOL },
        });
        expect(full.status).toBe(429);
        for (const peer of [laptop, pc2, third]) peer.ws.close();
    });
});

describe("relay going away", () => {
    test("a restart tells every socket when to come back", async () => {
        const { token } = await signIn("restart@example.com", A);
        const own = createRelay(sql);
        const config = loadConfig({ DATABASE_URL: "x", PUBLIC_URL: "http://kune.test" });
        const ownApp = createApp(sql, config, { sendSignInLink: async () => {} }, own);
        const ownServer = Bun.serve({ port: 0, fetch: ownApp.fetch, websocket: own.websocket });
        const peer = await connect(token, ownServer.port);
        own.close();
        expect(await peer.control("going_away")).toEqual({ type: "going_away", retry_after_ms: 5_000 });
        expect((await peer.closed).code).toBe(1001);
        ownServer.stop(true);
    });

    test("a full queue resets the channel at both ends", async () => {
        const a = await signIn("backpressure@example.com", A);
        const b = await signIn("backpressure@example.com", B);
        const own = createRelay(sql, { limits: { backpressureBytes: -1 } });
        const config = loadConfig({ DATABASE_URL: "x", PUBLIC_URL: "http://kune.test" });
        const ownApp = createApp(sql, config, { sendSignInLink: async () => {} }, own);
        const ownServer = Bun.serve({ port: 0, fetch: ownApp.fetch, websocket: own.websocket });
        const laptop = await connect(a.token, ownServer.port);
        const pc = await connect(b.token, ownServer.port);
        laptop.ws.send(frame(B));
        expect(await laptop.control("channel_reset")).toEqual({ type: "channel_reset", peer: B, channel: "00ff000000000001" });
        expect(await pc.control("channel_reset")).toEqual({ type: "channel_reset", peer: A, channel: "00ff000000000001" });
        own.close();
        ownServer.stop(true);
    });
});
