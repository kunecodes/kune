import { SETTINGS_VERSION, Settings } from "@kunecodes/shared";
import { backend } from "@/lib/backend";

type Raw = Record<string, unknown>;

// migrations[n] upgrades a version-n file to version n + 1.
const migrations: Record<number, (data: Raw) => Raw> = {};

const DEV_KEY = "kune.settings";

function isObject(value: unknown): value is Raw {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}

export async function readSettings(): Promise<{ settings: Settings; dirty: boolean }> {
    const raw = await backend<unknown>("settings_read", undefined, () =>
        JSON.parse(localStorage.getItem(DEV_KEY) ?? "null"),
    );
    if (!isObject(raw)) return { settings: Settings.parse({}), dirty: true };

    const { version: rawVersion, ...rest } = raw;
    const version = typeof rawVersion === "number" ? rawVersion : 1;

    let data: Raw = rest;
    for (let v = version; v < SETTINGS_VERSION; v++) data = migrations[v]?.(data) ?? data;

    return { settings: Settings.parse(data), dirty: version < SETTINGS_VERSION };
}

export function writeSettings(settings: Settings): Promise<void> {
    const value = { version: SETTINGS_VERSION, ...settings };
    return backend<void>("settings_write", { value }, () => {
        localStorage.setItem(DEV_KEY, JSON.stringify(value));
    });
}
