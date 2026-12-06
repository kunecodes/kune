import { Fragment, useState, type ReactNode } from "react";
import { cn } from "@/lib/cn";

export const SHELF_PRIORITY = {
    request: 30,
    notice: 20,
    progress: 10
} as const;

export type Openness = {
    open: boolean;
    onOpenChange: (open: boolean) => void;
};

export interface ShelfEntry {
    id: string;
    priority: number;
    // Opens by itself when nothing else is open: things waiting on an answer.
    urgent?: boolean;
    render: (openness: Openness) => ReactNode;
}

// The tray tucked under the composer's top edge. Goes right before the composer.
// Entries sort by priority (ties keep their order), and only one is open at a time.
export function Shelf({ entries }: { entries: ShelfEntry[] }) {
    const [picked, setPicked] = useState<string | null>(null);
    // Folding the open entry folds everything present, so no older urgent one
    // jumps open in its place; one that arrives later still does.
    const [folded, setFolded] = useState<string[]>([]);

    if (entries.length === 0) return null;

    const sorted = entries.toSorted((a, b) => b.priority - a.priority);
    const ids = sorted.map((entry) => entry.id);
    const open =
        picked && ids.includes(picked)
            ? picked
            : sorted.find((entry) => entry.urgent && !folded.includes(entry.id))
                  ?.id;

    const opennessOf = (id: string): Openness => ({
        open: id === open,
        onOpenChange: (next) => {
            if (next) {
                setPicked(id);
                setFolded([]);
            } else {
                setPicked(null);
                setFolded(ids);
            }
        }
    });

    return (
        <div
            data-slot="shelf"
            className={cn(
                "isolate mx-4.5 -mb-5.5 flex flex-col rounded-t-2xl border border-border p-1 pb-6.5 text-base",
                "bg-[color-mix(in_srgb,var(--color-surface)_55%,var(--color-bg))]",
                "transition-[opacity,translate] duration-200 ease-out starting:translate-y-2 starting:opacity-0",
                "motion-reduce:transition-none"
            )}
        >
            {sorted.map((entry) => (
                <Fragment key={entry.id}>
                    {entry.render(opennessOf(entry.id))}
                </Fragment>
            ))}
        </div>
    );
}
