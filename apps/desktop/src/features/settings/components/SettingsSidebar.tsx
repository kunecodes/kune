import type { SettingsCategory } from "@kunecodes/shared";
import { CategoryNav } from "@/features/settings/components/CategoryNav";
import { SettingsSearch } from "@/features/settings/components/SettingsSearch";

interface SettingsSidebarProps {
    query: string;
    onQueryChange: (query: string) => void;
    category: SettingsCategory;
    onCategoryChange: (category: SettingsCategory) => void;
    searching: boolean;
}

export function SettingsSidebar({
    query,
    onQueryChange,
    category,
    onCategoryChange,
    searching
}: SettingsSidebarProps) {
    return (
        <aside className="flex w-60 shrink-0 flex-col gap-3 border-r border-border bg-bg p-2">
            <SettingsSearch value={query} onChange={onQueryChange} />
            <CategoryNav
                active={category}
                onSelect={onCategoryChange}
                searching={searching}
            />
        </aside>
    );
}
