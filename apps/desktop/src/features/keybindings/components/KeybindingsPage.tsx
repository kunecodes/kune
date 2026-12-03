import { filterKeybindings, useKeybindings } from "@/features/keybindings/bindings";
import { KeybindingRow } from "@/features/keybindings/components/KeybindingRow";

export function KeybindingsPage({ query }: { query: string }) {
    const rows = filterKeybindings(useKeybindings(), query);

    return (
        <div className="flex flex-col">
            {rows.map((binding) => (
                <KeybindingRow key={binding.command.id} binding={binding} />
            ))}
        </div>
    );
}
