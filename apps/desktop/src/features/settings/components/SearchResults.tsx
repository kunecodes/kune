import { PAGES } from "@/features/settings/pages";

export function SearchResults({ query }: { query: string }) {
    const matches = PAGES.filter((page) => page.count(query) > 0);

    if (matches.length === 0) {
        return (
            <p className="py-10 text-center text-muted">
                No settings match “{query.trim()}”
            </p>
        );
    }

    return matches.map((page) => (
        <div key={page.id} className="pt-4 first:pt-1">
            <h3 className="text-xs font-medium tracking-wide text-muted uppercase">
                {page.label}
            </h3>
            {page.render(query)}
        </div>
    ));
}
