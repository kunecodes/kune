import { useState } from "react";
import { SettingsContent } from "@/features/settings/components/SettingsContent";
import { SettingsSidebar } from "@/features/settings/components/SettingsSidebar";
import { PAGES } from "@/features/settings/pages";

export function SettingsPanel() {
    const [query, setQuery] = useState("");
    const [pageId, setPageId] = useState(PAGES[0].id);

    const searching = query.trim() !== "";

    function selectPage(id: string) {
        setPageId(id);
        setQuery("");
    }

    return (
        <>
            <SettingsSidebar
                query={query}
                onQueryChange={setQuery}
                pageId={pageId}
                onPageChange={selectPage}
                searching={searching}
            />
            <SettingsContent query={query} pageId={pageId} searching={searching} />
        </>
    );
}
