import { useState } from "react";
import type { SettingsCategory } from "@kunecodes/shared";
import { SettingsContent } from "@/features/settings/components/SettingsContent";
import { SettingsSidebar } from "@/features/settings/components/SettingsSidebar";
import { searchSettings } from "@/features/settings/registry";

export function SettingsPanel() {
    const [query, setQuery] = useState("");
    const [category, setCategory] = useState<SettingsCategory>("general");

    const searching = query.trim() !== "";
    const results = searchSettings(query);

    function selectCategory(id: SettingsCategory) {
        setCategory(id);
        setQuery("");
    }

    return (
        <>
            <SettingsSidebar
                query={query}
                onQueryChange={setQuery}
                category={category}
                onCategoryChange={selectCategory}
                searching={searching}
            />
            <SettingsContent query={query} category={category} searching={searching} results={results} />
        </>
    );
}
