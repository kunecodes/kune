import type { Server } from "bun";
import type { Context } from "hono";

const MAX_KEYS = 50_000;

export interface SignInLimits {
    // Per IP address.
    pagesPerMinute: number;
    startsPerQuarterHour: number;
    tokensPerMinute: number;
    emailsPerHour: number;
    // Per email address, from one IP address and from all of them. The first is the lower, so
    // someone else can't use up an address's emails from one place.
    addressEmailsPerQuarterHour: number;
    addressEmailsPerHour: number;
    // From everyone. `Config.emailsPerDay` is the other one.
    allStartsPerMinute: number;
    allTokensPerMinute: number;
}

export const DEFAULT_SIGN_IN_LIMITS: SignInLimits = {
    pagesPerMinute: 120,
    startsPerQuarterHour: 30,
    tokensPerMinute: 120,
    emailsPerHour: 10,
    addressEmailsPerQuarterHour: 3,
    addressEmailsPerHour: 10,
    allStartsPerMinute: 300,
    allTokensPerMinute: 3_000,
};

export const MINUTE = 60_000;

// Counts per key in windows that start with the key's first use. In memory, like the relay: the
// server is one process.
export class RateLimiter {
    // Every window is as long, so this is also the order they end in.
    private readonly windows = new Map<string, { count: number; endsAt: number }>();

    constructor(
        private readonly max: number,
        private readonly windowMs: number,
        private readonly maxKeys = MAX_KEYS,
    ) {}

    take(key = "", now = performance.now()): boolean {
        for (const [old, window] of this.windows) {
            if (window.endsAt > now && this.windows.size <= this.maxKeys) break;
            this.windows.delete(old);
        }
        const window = this.windows.get(key);
        if (!window) {
            this.windows.set(key, { count: 1, endsAt: now + this.windowMs });
            return this.max > 0;
        }
        if (window.count >= this.max) return false;
        window.count++;
        return true;
    }

    get size(): number {
        return this.windows.size;
    }
}

// Who's asking, for limits. Behind the reverse proxy that's the last address in
// X-Forwarded-For, the one the proxy added; anyone else could write what they like there.
export function clientKey(c: Context): string {
    const server = c.env as Partial<Server<unknown>> | undefined;
    const peer = unmapped(server?.requestIP?.(c.req.raw)?.address ?? "unknown");
    const forwarded = isLocal(peer) ? c.req.header("X-Forwarded-For")?.split(",").at(-1)?.trim() : undefined;
    return network(unmapped(forwarded || peer));
}

function unmapped(address: string): string {
    return address.replace(/^::ffff:(?=\d+\.)/i, "");
}

function isLocal(address: string): boolean {
    return /^(127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|::1$|f[cd][0-9a-f]{2}:)/i.test(address);
}

// One customer usually has a whole IPv6 /64.
export function network(address: string): string {
    if (!address.includes(":")) return address;
    const [head = "", tail] = address.toLowerCase().split("::");
    const start = head.split(":").filter(Boolean);
    const end = (tail ?? "").split(":").filter(Boolean);
    const zeros = tail === undefined ? 0 : Math.max(0, 8 - start.length - end.length);
    const groups = [...start, ...Array<string>(zeros).fill("0"), ...end];
    return `${groups.slice(0, 4).map((group) => group.replace(/^0+(?=.)/, "")).join(":")}::/64`;
}
