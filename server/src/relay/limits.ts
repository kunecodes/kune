export interface Limits {
    socketBytesPerSecond: number;
    socketBurstBytes: number;
    socketFramesPerSecond: number;
    // The account's sockets share this: what one account can push through the relay.
    accountBytesPerSecond: number;
    accountBurstBytes: number;
    handshakesPerMinute: number;
    socketsPerAccount: number;
    // Above this many bytes queued for a socket, frames to it are dropped and the channel reset.
    backpressureBytes: number;
}

const MIB = 1024 * 1024;

export const DEFAULT_LIMITS: Limits = {
    socketBytesPerSecond: 4 * MIB,
    socketBurstBytes: 16 * MIB,
    socketFramesPerSecond: 2_000,
    accountBytesPerSecond: 8 * MIB,
    accountBurstBytes: 32 * MIB,
    handshakesPerMinute: 30,
    socketsPerAccount: 32,
    backpressureBytes: 8 * MIB,
};

export class TokenBucket {
    private tokens: number;
    private last = performance.now();

    constructor(
        private readonly perSecond: number,
        private readonly burst: number,
    ) {
        this.tokens = burst;
    }

    take(amount: number): boolean {
        const now = performance.now();
        this.tokens = Math.min(this.burst, this.tokens + ((now - this.last) / 1000) * this.perSecond);
        this.last = now;
        if (this.tokens < amount) return false;
        this.tokens -= amount;
        return true;
    }
}
