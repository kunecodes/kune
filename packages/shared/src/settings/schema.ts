import { z } from "zod";

// Bump when the settings shape changes incompatibly, and add a migration in the desktop app.
export const SETTINGS_VERSION = 1;

// User overrides only: command id → shortcut ("Mod+Shift+P"), or null to unbind. Defaults live with the commands.
// Entries that aren't a string or null are dropped instead of failing the whole map.
export const Keybindings = z.preprocess(
    (value) =>
        typeof value === "object" && value !== null && !Array.isArray(value)
            ? Object.fromEntries(
                  Object.entries(value).filter(([, binding]) => binding === null || typeof binding === "string")
              )
            : {},
    z.record(z.string(), z.string().nullable())
);
export type Keybindings = z.infer<typeof Keybindings>;

// A missing or malformed category falls back to its defaults; every field must have a `.catch`.
function category<T extends z.ZodObject>(schema: T) {
    return schema.catch(() => schema.parse({}));
}

export const Appearance = z.object({
    // A theme id; themes are defined in the desktop app.
    theme: z.string().catch("kune-dark")
});
export type Appearance = z.infer<typeof Appearance>;

export const Settings = z.object({
    appearance: category(Appearance),
    keybindings: Keybindings
});
export type Settings = z.infer<typeof Settings>;

export type SettingsCategory = keyof Settings;

export const DEFAULT_SETTINGS: Settings = Settings.parse({});
