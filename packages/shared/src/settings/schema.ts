import { z } from "zod";

// Bump when the settings shape changes incompatibly, and add a migration in the desktop app.
export const SETTINGS_VERSION = 1;

export const CURSOR_STYLES = ["block", "bar", "underline"] as const;

const General = z.object({
    confirmOnQuit: z.boolean().catch(true),
    restoreSessions: z.boolean().catch(true),
});

const Appearance = z.object({
    fontSize: z.number().int().min(10).max(20).catch(13),
    reduceMotion: z.boolean().catch(false),
});

const Terminal = z.object({
    fontSize: z.number().int().min(8).max(32).catch(13),
    cursorStyle: z.enum(CURSOR_STYLES).catch("bar"),
    scrollback: z.number().int().min(0).max(100_000).catch(10_000),
});

export const Settings = z.object({
    general: General.catch(() => General.parse({})),
    appearance: Appearance.catch(() => Appearance.parse({})),
    terminal: Terminal.catch(() => Terminal.parse({})),
});
export type Settings = z.infer<typeof Settings>;

export type SettingsCategory = keyof Settings;

export const DEFAULT_SETTINGS: Settings = Settings.parse({});
