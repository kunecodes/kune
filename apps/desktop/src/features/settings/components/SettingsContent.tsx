import { SearchResults } from "@/features/settings/components/SearchResults";
import { PAGES } from "@/features/settings/pages";
import { Modal } from "@/ui";

interface SettingsContentProps {
    query: string;
    pageId: string;
    searching: boolean;
}

export function SettingsContent({ query, pageId, searching }: SettingsContentProps) {
    const page = PAGES.find((p) => p.id === pageId) ?? PAGES[0];

    return (
        <section className="flex min-w-0 flex-1 flex-col">
            <div className="px-6 pt-3 pb-2 pr-12">
                <Modal.Title className="text-lg leading-8">{searching ? "Search results" : page.label}</Modal.Title>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
                {searching ? <SearchResults query={query} /> : page.render("")}
            </div>
        </section>
    );
}
