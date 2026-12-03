import { SettingList } from "@/features/settings/components/SettingList";
import { CATEGORIES, type AnySettingDef } from "@/features/settings/registry";

interface SearchResultsProps {
    query: string;
    results: AnySettingDef[];
}

export function SearchResults({ query, results }: SearchResultsProps) {
    if (results.length === 0) {
        return (
            <p className="py-10 text-center text-muted">
                No settings match “{query.trim()}”
            </p>
        );
    }

    return CATEGORIES.map(({ id, label }) => {
        const defs = results.filter((r) => r.category === id);
        if (defs.length === 0) return null;
        return (
            <div key={id} className="pt-2">
                <h3 className="text-xs font-medium tracking-wide text-muted uppercase">
                    {label}
                </h3>
                <SettingList defs={defs} />
            </div>
        );
    });
}
