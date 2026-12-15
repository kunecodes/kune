export function toHex(bytes: Uint8Array): string {
    return Buffer.from(bytes).toString("hex");
}

export function fromHex(hex: string, length: number): Uint8Array<ArrayBuffer> | null {
    if (hex.length !== length * 2 || !/^[0-9a-fA-F]*$/.test(hex)) {
        return null;
    }
    return new Uint8Array(Buffer.from(hex, "hex"));
}

export function concat(...parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
    const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
    let offset = 0;
    for (const part of parts) {
        out.set(part, offset);
        offset += part.length;
    }
    return out;
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export function isUuid(text: string): boolean {
    return UUID.test(text);
}

export function uuidFromBytes(bytes: Uint8Array): string {
    const hex = toHex(bytes);
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function uuidToBytes(uuid: string): Uint8Array<ArrayBuffer> {
    return new Uint8Array(Buffer.from(uuid.replaceAll("-", ""), "hex"));
}
