import { CategoryNav } from "@/features/settings/components/CategoryNav";
import { SettingsSearch } from "@/features/settings/components/SettingsSearch";

interface SettingsSidebarProps {
    query: string;
    onQueryChange: (query: string) => void;
    pageId: string;
    onPageChange: (pageId: string) => void;
    searching: boolean;
}

export function SettingsSidebar({
    query,
    onQueryChange,
    pageId,
    onPageChange,
    searching
}: SettingsSidebarProps) {
    return (
        <aside className="flex w-60 shrink-0 flex-col gap-3 border-r border-border bg-bg p-2">
            <SettingsSearch value={query} onChange={onQueryChange} />
            <CategoryNav
                active={pageId}
                onSelect={onPageChange}
                searching={searching}
            />
        </aside>
    );
}
