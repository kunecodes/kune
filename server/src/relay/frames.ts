// The frame header of `protocol::relay` (layout in docs/crates/protocol.md). The relay reads only
// this; the payload is a Noise message it can't decrypt.

export const SUBPROTOCOL = "kune-relay.2";
export const HEADER_LEN = 28;
export const MAX_PAYLOAD = 65_535;
export const MAX_FRAME = HEADER_LEN + MAX_PAYLOAD;
export const HANDSHAKE = 1;

const VERSION = 2;
const KINDS = new Set([1, 2, 3, 4]);
const INITIATOR = 0b0000_0001;

export interface FrameHeader {
    kind: number;
    peer: string;
    channel: string;
}

export function parseHeader(frame: Uint8Array): FrameHeader | null {
    if (frame.length < HEADER_LEN || frame.length > MAX_FRAME) return null;
    if (frame[0] !== VERSION || !KINDS.has(frame[1]!) || (frame[2]! & ~INITIATOR) !== 0 || frame[3] !== 0) return null;
    const bytes = Buffer.from(frame.buffer, frame.byteOffset, HEADER_LEN);
    const peer = bytes.toString("hex", 4, 20);
    return {
        kind: frame[1]!,
        peer: `${peer.slice(0, 8)}-${peer.slice(8, 12)}-${peer.slice(12, 16)}-${peer.slice(16, 20)}-${peer.slice(20)}`,
        channel: bytes.toString("hex", 20, 28),
    };
}

export function stampSender(frame: Uint8Array, sender: string): void {
    frame.set(Buffer.from(sender.replaceAll("-", ""), "hex"), 4);
}
