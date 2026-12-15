import { expect, test } from "bun:test";

import { parseKeys } from "./allowlist";
import { concat, uuidToBytes } from "./bytes";
import { FrameKind, HEADER_LEN, LOGIN_CONTEXT, MAX_FRAME_LEN, loginPayload, parseHeader } from "./frame";

const to = "00000000-0000-0000-0000-000000000001";
const from = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";

test("reads the header like protocol::relay writes it", () => {
    const frame = concat(new Uint8Array([1, 3]), uuidToBytes(to), uuidToBytes(from), new Uint8Array([9]));
    expect(parseHeader(frame)).toEqual({ kind: FrameKind.Final, to, from });
});

test("rejects short, oversized, unversioned and unknown frames", () => {
    const header = concat(new Uint8Array([1, 1]), uuidToBytes(to), uuidToBytes(from));
    expect(parseHeader(header.subarray(0, HEADER_LEN - 1))).toBeNull();
    expect(parseHeader(concat(header, new Uint8Array(MAX_FRAME_LEN - HEADER_LEN + 1)))).toBeNull();
    expect(parseHeader(concat(header, new Uint8Array(MAX_FRAME_LEN - HEADER_LEN)))).not.toBeNull();
    const version = header.slice();
    version[0] = 2;
    expect(parseHeader(version)).toBeNull();
    const kind = header.slice();
    kind[1] = 9;
    expect(parseHeader(kind)).toBeNull();
});

test("the login payload is the context, the nonce and the device ID", () => {
    const payload = loginPayload(new Uint8Array(32).fill(7), to);
    expect(payload.subarray(0, LOGIN_CONTEXT.length)).toEqual(LOGIN_CONTEXT);
    expect(payload.length).toBe(LOGIN_CONTEXT.length + 32 + 16);
    expect(payload[payload.length - 1]).toBe(1);
});

test("parses allowlists with comments and commas", () => {
    const a = "aa".repeat(32);
    const b = "BB".repeat(32);
    expect(parseKeys(`# devices\n${a}  # laptop\n\n ${b},${a}\n`)).toEqual(new Set([a, b.toLowerCase()]));
    expect(() => parseKeys(`${a}\nnope\n`)).toThrow("line 2");
});
