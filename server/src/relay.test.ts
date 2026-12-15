import { afterEach, expect, test } from "bun:test";

import { concat, fromHex, toHex, uuidToBytes } from "./bytes";
import { FrameKind, LOGIN_REFUSED, LOGIN_REPLACED, loginPayload } from "./frame";
import { createRelay } from "./relay";
import { montgomeryKey } from "./xeddsa";

type Device = { id: string; key: string; sign: (message: Uint8Array<ArrayBuffer>) => Promise<string> };

// A plain Ed25519 key whose Edwards point has sign bit 0 is exactly what XEdDSA verifies
// against, so its signatures stand in for a device's XEdDSA ones.
async function device(): Promise<Device> {
    for (;;) {
        const pair = (await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"])) as CryptoKeyPair;
        const edwards = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
        if ((edwards[31]! & 0x80) !== 0) {
            continue;
        }
        return {
            id: crypto.randomUUID(),
            key: toHex(montgomeryKey(edwards)),
            sign: async (message) => toHex(new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, message)))
        };
    }
}

type Event = { text: string } | { binary: Uint8Array } | { closed: { code: number; reason: string } };

class Client {
    private events: Event[] = [];
    private waiting: ((event: Event) => void)[] = [];

    constructor(readonly ws: WebSocket) {
        ws.binaryType = "arraybuffer";
        ws.onmessage = (message) =>
            this.push(
                typeof message.data === "string"
                    ? { text: message.data }
                    : { binary: new Uint8Array(message.data as ArrayBuffer) }
            );
        ws.onclose = (close) => this.push({ closed: { code: close.code, reason: close.reason } });
    }

    private push(event: Event) {
        const waiter = this.waiting.shift();
        if (waiter) {
            waiter(event);
        } else {
            this.events.push(event);
        }
    }

    next(timeoutMs = 2000): Promise<Event> {
        const event = this.events.shift();
        if (event) {
            return Promise.resolve(event);
        }
        return new Promise((resolve, reject) => {
            const timer = setTimeout(() => reject(new Error("timed out")), timeoutMs);
            this.waiting.push((event) => {
                clearTimeout(timer);
                resolve(event);
            });
        });
    }

    async nothingWithin(ms: number) {
        const outcome = await this.next(ms).then(
            () => "event",
            () => "nothing"
        );
        expect(outcome).toBe("nothing");
    }

    async closed(): Promise<{ code: number; reason: string }> {
        for (;;) {
            const event = await this.next();
            if ("closed" in event) {
                return event.closed;
            }
        }
    }
}

const servers: Bun.Server<unknown>[] = [];
afterEach(() => {
    for (const server of servers.splice(0)) {
        server.stop(true);
    }
});

function start(keys: string[], loginTimeoutMs?: number) {
    const relay = createRelay({ allowlist: new Set(keys), loginTimeoutMs, log: () => {} });
    const server = Bun.serve({
        port: 0,
        fetch: (request, server) => relay.upgrade(request, server),
        websocket: relay.websocket
    });
    servers.push(server as Bun.Server<unknown>);
    return { relay, url: `ws://localhost:${server.port}/relay` };
}

async function open(url: string): Promise<Client> {
    const client = new Client(new WebSocket(url));
    await new Promise((resolve, reject) => {
        client.ws.addEventListener("open", resolve, { once: true });
        client.ws.addEventListener("error", reject, { once: true });
    });
    return client;
}

async function login(url: string, device: Device, sign = device): Promise<Client> {
    const client = await open(url);
    const challenge = await client.next();
    if (!("text" in challenge)) {
        throw new Error("expected a challenge");
    }
    const { nonce } = JSON.parse(challenge.text);
    const signature = await sign.sign(loginPayload(fromHex(nonce, 32)!, device.id));
    client.ws.send(JSON.stringify({ type: "login", device_id: device.id, public_key: device.key, signature }));
    return client;
}

async function welcomed(url: string, device: Device): Promise<Client> {
    const client = await login(url, device);
    expect(await client.next()).toEqual({ text: JSON.stringify({ type: "welcome" }) });
    return client;
}

function frame(kind: FrameKind, to: string, from: string, payload: number[] = []) {
    return concat(new Uint8Array([1, kind]), uuidToBytes(to), uuidToBytes(from), new Uint8Array(payload));
}

test("routes frames between logged-in devices by `to`", async () => {
    const [a, b] = [await device(), await device()];
    const { relay, url } = start([a.key, b.key]);
    const clientA = await welcomed(url, a);
    const clientB = await welcomed(url, b);
    expect(relay.isConnected(a.id) && relay.isConnected(b.id)).toBe(true);

    const toB = frame(FrameKind.Handshake, b.id, a.id, [1, 2, 3]);
    clientA.ws.send(toB);
    expect(await clientB.next()).toEqual({ binary: toB });
    const toA = frame(FrameKind.Final, a.id, b.id, [4]);
    clientB.ws.send(toA);
    expect(await clientA.next()).toEqual({ binary: toA });
});

test("drops frames claiming another sender, and frames for offline devices", async () => {
    const [a, b, c] = [await device(), await device(), await device()];
    const { url } = start([a.key, b.key, c.key]);
    const clientA = await welcomed(url, a);
    const clientB = await welcomed(url, b);

    clientA.ws.send(frame(FrameKind.Final, b.id, c.id));
    clientA.ws.send(frame(FrameKind.Final, c.id, a.id));
    const real = frame(FrameKind.Final, b.id, a.id, [7]);
    clientA.ws.send(real);
    expect(await clientB.next()).toEqual({ binary: real });
    await clientB.nothingWithin(100);
});

test("refuses keys that aren't on the allowlist", async () => {
    const [a, stranger] = [await device(), await device()];
    const { url } = start([a.key]);
    const client = await login(url, stranger);
    expect(await client.closed()).toEqual({ code: LOGIN_REFUSED, reason: "unknown key" });
});

test("refuses a signature made with another key", async () => {
    const [a, b] = [await device(), await device()];
    const { url } = start([a.key, b.key]);
    const client = await login(url, a, b);
    expect(await client.closed()).toEqual({ code: LOGIN_REFUSED, reason: "bad signature" });
});

test("refuses a device ID held by another key, and replaces a connection of the same key", async () => {
    const [a, b] = [await device(), await device()];
    const { relay, url } = start([a.key, b.key]);
    const first = await welcomed(url, a);

    const impostor = await login(url, { ...b, id: a.id });
    expect(await impostor.closed()).toEqual({ code: LOGIN_REFUSED, reason: "device ID in use by another key" });

    const second = await welcomed(url, a);
    expect((await first.closed()).code).toBe(LOGIN_REPLACED);
    expect(relay.isConnected(a.id)).toBe(true);
    const clientB = await welcomed(url, b);
    const toA = frame(FrameKind.Final, a.id, b.id);
    clientB.ws.send(toA);
    expect(await second.next()).toEqual({ binary: toA });
});

test("refuses frames before a login, and logins that take too long", async () => {
    const a = await device();
    const { url } = start([a.key], 100);
    const early = await open(url);
    await early.next();
    early.ws.send(frame(FrameKind.Final, a.id, a.id));
    expect(await early.closed()).toEqual({ code: LOGIN_REFUSED, reason: "expected a login" });

    const slow = await open(url);
    expect(await slow.closed()).toEqual({ code: LOGIN_REFUSED, reason: "login timed out" });
});

test("closes a device that sends a malformed frame, and forgets it", async () => {
    const a = await device();
    const { relay, url } = start([a.key]);
    const client = await welcomed(url, a);
    client.ws.send(new Uint8Array([1, 2, 3]));
    expect((await client.closed()).code).toBe(1003);
    expect(relay.isConnected(a.id)).toBe(false);
});

test("answers a plain request with 426", async () => {
    const { url } = start([]);
    const response = await fetch(url.replace("ws://", "http://"));
    expect(response.status).toBe(426);
});
