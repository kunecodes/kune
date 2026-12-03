import type { Icon } from "@phosphor-icons/react";
import {
    GearSixIcon,
    PaintBrushIcon,
    TerminalWindowIcon
} from "@phosphor-icons/react";
import type { Settings, SettingsCategory } from "@kunecodes/shared";

export interface CategoryDef {
    id: SettingsCategory;
    label: string;
    icon: Icon;
}

export const CATEGORIES: CategoryDef[] = [
    { id: "general", label: "General", icon: GearSixIcon },
    { id: "appearance", label: "Appearance", icon: PaintBrushIcon },
    { id: "terminal", label: "Terminal", icon: TerminalWindowIcon }
];

export type SettingControl<V> = [V] extends [boolean]
    ? { type: "switch" }
    : [V] extends [number]
      ? { type: "number"; min: number; max: number; step?: number }
      : [V] extends [string]
        ? { type: "select"; options: { value: V; label: string }[] }
        : never;

export interface SettingDef<
    C extends SettingsCategory = SettingsCategory,
    K extends keyof Settings[C] = keyof Settings[C]
> {
    category: C;
    key: K;
    label: string;
    description?: string;
    keywords?: string[];
    control: SettingControl<Settings[C][K]>;
}

export type AnySettingDef = {
    [C in SettingsCategory]: {
        [K in keyof Settings[C]]: SettingDef<C, K>;
    }[keyof Settings[C]];
}[SettingsCategory];

function setting<C extends SettingsCategory, K extends keyof Settings[C]>(
    def: SettingDef<C, K>
): AnySettingDef {
    return def as AnySettingDef;
}

export const SETTINGS: AnySettingDef[] = [
    setting({
        category: "general",
        key: "confirmOnQuit",
        label: "Confirm before quitting",
        description:
            "Ask for confirmation when closing Kune while agents are running",
        keywords: ["exit", "close"],
        control: { type: "switch" }
    }),
    setting({
        category: "general",
        key: "restoreSessions",
        label: "Restore sessions on launch",
        description: "Reopen the agents and panes from your last session",
        keywords: ["startup", "reopen"],
        control: { type: "switch" }
    }),
    setting({
        category: "appearance",
        key: "fontSize",
        label: "Interface font size",
        description: "Base font size of the interface, in pixels",
        keywords: ["text", "zoom", "ui"],
        control: { type: "number", min: 10, max: 20 }
    }),
    setting({
        category: "appearance",
        key: "reduceMotion",
        label: "Reduce motion",
        description: "Minimize animations and transitions",
        keywords: ["animation", "accessibility"],
        control: { type: "switch" }
    }),
    setting({
        category: "terminal",
        key: "fontSize",
        label: "Font size",
        description: "Font size of terminal panes, in pixels",
        keywords: ["text"],
        control: { type: "number", min: 8, max: 32 }
    }),
    setting({
        category: "terminal",
        key: "cursorStyle",
        label: "Cursor style",
        control: {
            type: "select",
            options: [
                { value: "block", label: "Block" },
                { value: "bar", label: "Bar" },
                { value: "underline", label: "Underline" }
            ]
        }
    }),
    setting({
        category: "terminal",
        key: "scrollback",
        label: "Scrollback",
        description: "Number of lines kept in each terminal's history",
        keywords: ["history", "lines", "buffer"],
        control: { type: "number", min: 0, max: 100_000, step: 1000 }
    })
];

export function searchSettings(query: string): AnySettingDef[] {
    const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) return [];

    return SETTINGS.filter((def) => {
        const category =
            CATEGORIES.find((c) => c.id === def.category)?.label ?? "";
        const haystack = [
            def.label,
            def.description,
            category,
            ...(def.keywords ?? [])
        ]
            .join(" ")
            .toLowerCase();
        return terms.every((term) => haystack.includes(term));
    });
}
