import type { Settings, SettingsCategory } from "@kunecodes/shared";
import { matchesQuery } from "@/features/settings/search";
import { THEMES } from "@/features/theme/registry";

// Plain value settings (switch/number/select rows). Keybindings have their own page.
export type ValueCategory = Exclude<SettingsCategory, "keybindings">;

export type SettingControl<V> = [V] extends [boolean]
    ? { type: "switch" }
    : [V] extends [number]
      ? { type: "number"; min: number; max: number; step?: number }
      : [V] extends [string]
        ? { type: "select"; options: { value: V; label: string }[] }
        : never;

export interface SettingDef<C extends ValueCategory, K extends keyof Settings[C] & string> {
    category: C;
    key: K;
    label: string;
    description?: string;
    keywords?: string[];
    control: SettingControl<Settings[C][K]>;
}

export interface AnySettingDef {
    category: string;
    key: string;
    label: string;
    description?: string;
    keywords?: string[];
    control:
        | { type: "switch" }
        | { type: "number"; min: number; max: number; step?: number }
        | { type: "select"; options: { value: string; label: string }[] };
}

// Type-checks the control against the schema value, then erases to the shape the UI renders.
export function setting<C extends ValueCategory, K extends keyof Settings[C] & string>(
    def: SettingDef<C, K>
): AnySettingDef {
    return def as AnySettingDef;
}

export const SETTINGS: AnySettingDef[] = [
    setting({
        category: "appearance",
        key: "theme",
        label: "Theme",
        description: "Colors used across the app",
        keywords: ["color", "dark", "light"],
        control: { type: "select", options: THEMES.map((theme) => ({ value: theme.id, label: theme.name })) }
    })
];

export function filterSettings(category: ValueCategory, query: string, pageLabel: string): AnySettingDef[] {
    return SETTINGS.filter(
        (def) =>
            def.category === category &&
            matchesQuery(query, [def.label, def.description, pageLabel, ...(def.keywords ?? [])])
    );
}
