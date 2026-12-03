import type { ReactNode } from "react";
import { KeyboardIcon, PaintBrushIcon, type Icon } from "@phosphor-icons/react";
import { currentKeybindings, filterKeybindings } from "@/features/keybindings/bindings";
import { KeybindingsPage } from "@/features/keybindings/components/KeybindingsPage";
import { SettingList } from "@/features/settings/components/SettingList";
import { filterSettings, type ValueCategory } from "@/features/settings/registry";

export interface SettingsPage {
    id: string;
    label: string;
    icon: Icon;
    render: (query: string) => ReactNode;
    count: (query: string) => number;
}

export function valueSettingsPage(category: ValueCategory, label: string, icon: Icon): SettingsPage {
    return {
        id: category,
        label,
        icon,
        render: (query) => <SettingList defs={filterSettings(category, query, label)} />,
        count: (query) => filterSettings(category, query, label).length
    };
}

export const PAGES: SettingsPage[] = [
    valueSettingsPage("appearance", "Appearance", PaintBrushIcon),
    {
        id: "keybindings",
        label: "Keybindings",
        icon: KeyboardIcon,
        render: (query) => <KeybindingsPage query={query} />,
        count: (query) => filterKeybindings(currentKeybindings(), query).length
    }
];
