// XEdDSA verification. Devices sign with their X25519 key (see `crates/relay/src/xeddsa.rs`);
// the signature is plain Ed25519 against the Edwards point with the key's `u`, sign bit 0.

const P = 2n ** 255n - 19n;

function fromLittleEndian(bytes: Uint8Array): bigint {
    let n = 0n;
    for (let i = bytes.length - 1; i >= 0; i--) {
        n = (n << 8n) | BigInt(bytes[i]!);
    }
    return n;
}

function toLittleEndian(n: bigint): Uint8Array<ArrayBuffer> {
    const bytes = new Uint8Array(32);
    for (let i = 0; i < 32; i++) {
        bytes[i] = Number(n & 0xffn);
        n >>= 8n;
    }
    return bytes;
}

function power(base: bigint, exponent: bigint): bigint {
    let result = 1n;
    base %= P;
    while (exponent > 0n) {
        if (exponent & 1n) {
            result = (result * base) % P;
        }
        base = (base * base) % P;
        exponent >>= 1n;
    }
    return result;
}

export function edwardsKey(montgomery: Uint8Array): Uint8Array<ArrayBuffer> | null {
    if (montgomery.length !== 32 || (montgomery[31]! & 0x80) !== 0) {
        return null;
    }
    const u = fromLittleEndian(montgomery);
    if (u >= P || u === P - 1n) {
        return null;
    }
    const y = (((u - 1n + P) % P) * power(u + 1n, P - 2n)) % P;
    return toLittleEndian(y);
}

export function montgomeryKey(edwards: Uint8Array): Uint8Array<ArrayBuffer> {
    const y = fromLittleEndian(edwards) & ((1n << 255n) - 1n);
    const u = (((1n + y) % P) * power((1n - y + P) % P, P - 2n)) % P;
    return toLittleEndian(u);
}

export async function verify(
    publicKey: Uint8Array,
    message: Uint8Array<ArrayBuffer>,
    signature: Uint8Array<ArrayBuffer>
): Promise<boolean> {
    const edwards = edwardsKey(publicKey);
    if (!edwards || signature.length !== 64) {
        return false;
    }
    try {
        const key = await crypto.subtle.importKey("raw", edwards, { name: "Ed25519" }, false, [
            "verify"
        ]);
        return await crypto.subtle.verify("Ed25519", key, signature, message);
    } catch {
        return false;
    }
}
