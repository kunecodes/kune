import { filterKeybindings, useKeybindings, type ResolvedKeybinding } from "@/features/keybindings/bindings";
import { KeybindingRow } from "@/features/keybindings/components/KeybindingRow";

function groupByCategory(rows: ResolvedKeybinding[]): [string, ResolvedKeybinding[]][] {
    const groups = new Map<string, ResolvedKeybinding[]>();
    for (const row of rows) {
        const { category } = row.command;
        groups.set(category, [...(groups.get(category) ?? []), row]);
    }
    return [...groups];
}

export function KeybindingsPage({ query }: { query: string }) {
    const groups = groupByCategory(filterKeybindings(useKeybindings(), query));

    return (
        <div className="flex flex-col gap-5 pt-2">
            {groups.map(([category, rows]) => (
                <section key={category}>
                    <h4 className="text-sm font-medium text-muted">{category}</h4>
                    <div className="flex flex-col">
                        {rows.map((binding) => (
                            <KeybindingRow key={binding.command.id} binding={binding} />
                        ))}
                    </div>
                </section>
            ))}
        </div>
    );
}
