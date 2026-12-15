import { describe, expect, test } from "bun:test";

import { fromHex } from "./bytes";
import { edwardsKey, verify } from "./xeddsa";

const fixture = (name: string) => Bun.file(new URL(`./fixtures/${name}`, import.meta.url)).text();

describe("xeddsa", async () => {
    // Made by `crates/relay/src/xeddsa.rs` (`matches_the_servers_vector`).
    const publicKey = fromHex((await fixture("xeddsa_public_key.txt")).trim(), 32)!;
    const signature = fromHex((await fixture("xeddsa_signature.txt")).trim(), 64)!;
    const message = new TextEncoder().encode("kune");

    test("verifies the Rust side's signature", async () => {
        expect(await verify(publicKey, message, signature)).toBe(true);
    });

    test("rejects another message, a tampered signature or another key", async () => {
        expect(await verify(publicKey, new TextEncoder().encode("kunE"), signature)).toBe(false);
        for (const index of [0, 31, 32, 63]) {
            const tampered = signature.slice();
            tampered[index]! ^= 1;
            expect(await verify(publicKey, message, tampered)).toBe(false);
        }
        const otherKey = publicKey.slice();
        otherKey[0]! ^= 1;
        expect(await verify(otherKey, message, signature)).toBe(false);
    });

    test("refuses keys that aren't X25519 keys", () => {
        const high = publicKey.slice();
        high[31]! |= 0x80;
        expect(edwardsKey(high)).toBeNull();
        expect(edwardsKey(new Uint8Array(31))).toBeNull();
        const minusOne = new Uint8Array(32).fill(0xff);
        minusOne[0] = 0xec;
        minusOne[31] = 0x7f;
        expect(edwardsKey(minusOne)).toBeNull();
    });
});
