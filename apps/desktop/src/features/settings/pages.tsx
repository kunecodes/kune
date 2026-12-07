import type { ReactNode } from "react";
import { ArchiveIcon, KeyboardIcon, PaintBrushIcon, PlugsConnectedIcon, type Icon } from "@phosphor-icons/react";
import {
    filterProviders,
    providerIds,
    PROVIDERS_LABEL,
    ProvidersPage
} from "@/features/harnesses/components/ProvidersPage";
import { currentKeybindings, filterKeybindings } from "@/features/keybindings/bindings";
import { KeybindingsPage } from "@/features/keybindings/components/KeybindingsPage";
import { SettingList } from "@/features/settings/components/SettingList";
import { filterSettings, type ValueCategory } from "@/features/settings/registry";
import {
    ARCHIVED_LABEL,
    ArchivedThreadsPage,
    filterArchived
} from "@/features/threads/components/ArchivedThreadsPage";
import { useThreads } from "@/features/threads/store";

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
        id: "providers",
        label: PROVIDERS_LABEL,
        icon: PlugsConnectedIcon,
        render: (query) => <ProvidersPage query={query} />,
        count: (query) => filterProviders(providerIds(), query).length
    },
    {
        id: "keybindings",
        label: "Keybindings",
        icon: KeyboardIcon,
        render: (query) => <KeybindingsPage query={query} />,
        count: (query) => filterKeybindings(currentKeybindings(), query).length
    },
    {
        id: "archived",
        label: ARCHIVED_LABEL,
        icon: ArchiveIcon,
        render: (query) => <ArchivedThreadsPage query={query} />,
        count: (query) => filterArchived(useThreads.getState().threads, query).length
    }
];
