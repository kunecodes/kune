import type { SettingsCategory } from "@kunecodes/shared";
import { SearchResults } from "@/features/settings/components/SearchResults";
import { SettingList } from "@/features/settings/components/SettingList";
import { CATEGORIES, SETTINGS, type AnySettingDef } from "@/features/settings/registry";
import { Modal } from "@/ui";

interface SettingsContentProps {
    query: string;
    category: SettingsCategory;
    searching: boolean;
    results: AnySettingDef[];
}

export function SettingsContent({ query, category, searching, results }: SettingsContentProps) {
    const title = searching ? "Search results" : CATEGORIES.find((c) => c.id === category)?.label;

    return (
        <section className="flex min-w-0 flex-1 flex-col">
            <div className="px-6 pt-5 pb-2 pr-12">
                <Modal.Title>{title}</Modal.Title>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
                {searching ? (
                    <SearchResults query={query} results={results} />
                ) : (
                    <SettingList defs={SETTINGS.filter((def) => def.category === category)} />
                )}
            </div>
        </section>
    );
}
