import { concat, uuidFromBytes, uuidToBytes } from "./bytes";

// Mirrors `protocol::relay` (crates/protocol/src/relay.rs).
export const RELAY_VERSION = 1;
export const HEADER_LEN = 2 + 16 + 16;
export const NOISE_MAX_MESSAGE = 65_535;
export const MAX_FRAME_LEN = HEADER_LEN + NOISE_MAX_MESSAGE;

export const LOGIN_CONTEXT = new TextEncoder().encode("kune relay login v1\0");
export const LOGIN_NONCE_LEN = 32;
export const LOGIN_REFUSED = 4001;
export const LOGIN_REPLACED = 4002;

export enum FrameKind {
    Handshake = 1,
    Chunk = 2,
    Final = 3,
    Close = 4
}

export type FrameHeader = {
    kind: FrameKind;
    to: string;
    from: string;
};

export function parseHeader(frame: Uint8Array): FrameHeader | null {
    if (frame.length < HEADER_LEN || frame.length > MAX_FRAME_LEN) {
        return null;
    }
    const kind = frame[1]!;
    if (frame[0] !== RELAY_VERSION || kind < FrameKind.Handshake || kind > FrameKind.Close) {
        return null;
    }
    return {
        kind,
        to: uuidFromBytes(frame.subarray(2, 18)),
        from: uuidFromBytes(frame.subarray(18, 34))
    };
}

export function loginPayload(nonce: Uint8Array, deviceId: string): Uint8Array<ArrayBuffer> {
    return concat(LOGIN_CONTEXT, nonce, uuidToBytes(deviceId));
}
