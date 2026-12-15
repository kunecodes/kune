export function randomToken(bytes = 32): string {
    return Buffer.from(crypto.getRandomValues(new Uint8Array(bytes))).toString("base64url");
}

export function hashToken(token: string): string {
    return new Bun.CryptoHasher("sha256").update(token).digest("hex");
}

export function pkceChallenge(verifier: string): string {
    return new Bun.CryptoHasher("sha256").update(verifier).digest("base64url");
}

export function minutesFromNow(minutes: number): Date {
    return new Date(Date.now() + minutes * 60_000);
}

export function daysFromNow(days: number): Date {
    return minutesFromNow(days * 24 * 60);
}
