import { readFileSync } from "node:fs";

// Hex X25519 keys separated by whitespace or commas; `#` comments run to the end of the line.
export function parseKeys(text: string): Set<string> {
    const keys = new Set<string>();
    text.split("\n").forEach((line, index) => {
        for (const key of (line.split("#")[0] ?? "").split(/[\s,]+/)) {
            if (key === "") {
                continue;
            }
            if (!/^[0-9a-fA-F]{64}$/.test(key)) {
                throw new Error(`line ${index + 1}: ${JSON.stringify(key)} isn't a 32-byte hex key`);
            }
            keys.add(key.toLowerCase());
        }
    });
    return keys;
}

export function loadAllowlist(env: Record<string, string | undefined>): Set<string> {
    const keys = parseKeys(env.KUNE_RELAY_KEYS ?? "");
    if (env.KUNE_RELAY_KEYS_FILE) {
        for (const key of parseKeys(readFileSync(env.KUNE_RELAY_KEYS_FILE, "utf8"))) {
            keys.add(key);
        }
    }
    return keys;
}
