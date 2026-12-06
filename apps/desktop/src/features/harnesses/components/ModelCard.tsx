import type { Model } from "@kunecodes/shared";
import { type KeyboardEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import { CaretRightIcon, MagnifyingGlassIcon, StarIcon } from "@phosphor-icons/react";
import { HarnessIcon, harnessLabel } from "@/features/harnesses/components/HarnessIcon";
import { effortLabel, useStarred } from "@/features/harnesses/models";
import { cn } from "@/lib/cn";
import { Tooltip } from "@/ui";

// A row is 32px plus the list's 2px gap; tabs and scrolling count in rows.
export const ROW_PITCH = 34;
const VISIBLE_ROWS = 7;

export const SEARCH_ID = "model-picker-search";

// The footer row whose card is open beside the picker.
export type Side = "fast" | "effort";

interface Row {
    model: Model;
    starred: boolean;
}

// A run of rows the tabs jump to: the starred ones, then the harness's.
interface Group {
    id: string;
    label: string;
    start: number;
}

function matches(model: Model, query: string) {
    return `${model.name} ${model.id}`.toLowerCase().includes(query);
}

export interface ModelCardProps {
    harness: string;
    models: Model[];
    model: Model;
    effort: string | null;
    fast: boolean;
    onPick: (model: Model) => void;
    side: Side | null;
    onToggleSide: (side: Side) => void;
}

// Tabs to jump between groups, a search, the models, and the picked one's fast mode and effort.
export function ModelCard({ harness, models, model, effort, fast, onPick, side, onToggleSide }: ModelCardProps) {
    const [starred, toggleStar] = useStarred();
    const [query, setQuery] = useState("");
    const listRef = useRef<HTMLDivElement>(null);

    const { rows, groups } = useMemo(() => {
        const top: Row[] = [];
        const rest: Row[] = [];
        for (const m of models) {
            const row = { model: m, starred: starred.includes(m.id) };
            (row.starred ? top : rest).push(row);
        }
        const groups: Group[] = [];
        if (top.length) groups.push({ id: "starred", label: "Starred", start: 0 });
        if (rest.length) groups.push({ id: harness, label: harnessLabel(harness), start: top.length });
        return { rows: [...top, ...rest], groups };
    }, [models, starred, harness]);

    const q = query.trim().toLowerCase();
    const shown = q ? rows.filter((row) => matches(row.model, q)) : rows;
    const selectedIndex = shown.findIndex((row) => row.model.id === model.id);
    const [active, setActive] = useState(Math.max(0, selectedIndex));
    // Keyboard moves scroll the active row into view; the pointer doesn't.
    const keyboardRef = useRef(false);

    // Opens on the current model: at the top when it's near there, else centred.
    useLayoutEffect(() => {
        const list = listRef.current;
        if (!list || selectedIndex < VISIBLE_ROWS - 2) return;
        list.scrollTop = (selectedIndex - Math.floor(VISIBLE_ROWS / 2)) * ROW_PITCH;
        // Once, on open.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    useLayoutEffect(() => {
        if (!keyboardRef.current) return;
        listRef.current
            ?.querySelector<HTMLElement>(`[data-index="${active}"]`)
            ?.scrollIntoView({ block: "nearest" });
    }, [active]);

    const pick = (row: Row) => {
        if (row.model.id !== model.id) onPick(row.model);
    };

    const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
        const last = shown.length - 1;
        const move = (next: number) => {
            event.preventDefault();
            keyboardRef.current = true;
            setActive(Math.max(0, Math.min(last, next)));
        };
        switch (event.key) {
            case "ArrowDown":
                return move(active + 1);
            case "ArrowUp":
                return move(active - 1);
            case "PageDown":
                return move(active + VISIBLE_ROWS);
            case "PageUp":
                return move(active - VISIBLE_ROWS);
            case "Enter": {
                event.preventDefault();
                const row = shown[active];
                if (row) pick(row);
                return;
            }
        }
    };

    // The lit tab is the highlighted row's group.
    const viewed = [...groups].reverse().find((g) => g.start <= active)?.id;

    return (
        <div className="flex flex-col">
            {/* Searching flattens the list, so the tabs step aside; one group has nothing to jump between. */}
            {!q && groups.length > 1 && (
                <div className="flex h-8 shrink-0 items-center gap-0.5">
                    {groups.map((group) => (
                        <Tooltip key={group.id} content={group.label} side="top">
                            <button
                                type="button"
                                aria-label={`Jump to ${group.label}`}
                                onClick={() => {
                                    listRef.current?.scrollTo({ top: group.start * ROW_PITCH });
                                    keyboardRef.current = false;
                                    setActive(group.start);
                                }}
                                className={cn(
                                    "inline-flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md outline-none",
                                    "transition-[background-color,opacity] duration-150",
                                    viewed === group.id ? "bg-hover" : "opacity-60 hover:bg-raised hover:opacity-100"
                                )}
                            >
                                {group.id === "starred" ? (
                                    <StarIcon weight="fill" className="size-3.5 text-warning" />
                                ) : (
                                    <HarnessIcon harness={group.id} className="size-3.5" />
                                )}
                            </button>
                        </Tooltip>
                    ))}
                </div>
            )}

            <label className="-mx-1 mb-1 flex shrink-0 items-center gap-2 border-b border-border px-3.5">
                <MagnifyingGlassIcon className="size-3.5 shrink-0 text-muted/75" />
                <input
                    id={SEARCH_ID}
                    value={query}
                    onChange={(event) => {
                        setQuery(event.target.value);
                        keyboardRef.current = false;
                        setActive(0);
                        listRef.current?.scrollTo({ top: 0 });
                    }}
                    onKeyDown={onKeyDown}
                    placeholder="Search models…"
                    aria-label="Search models"
                    aria-activedescendant={shown[active] ? `model-row-${active}` : undefined}
                    spellCheck={false}
                    autoComplete="off"
                    className="h-8 w-full bg-transparent text-xs text-text outline-none placeholder:text-muted/75"
                />
            </label>

            <div
                ref={listRef}
                role="listbox"
                aria-label="Models"
                style={{ maxHeight: VISIBLE_ROWS * ROW_PITCH }}
                className="flex flex-col gap-0.5 overflow-y-auto overscroll-contain [&::-webkit-scrollbar]:hidden"
            >
                {shown.length === 0 && (
                    <p className="px-2.5 py-3 text-center text-xs text-muted/75">No models match.</p>
                )}
                {shown.map((row, index) => (
                    <ModelRow
                        key={row.model.id}
                        harness={harness}
                        index={index}
                        row={row}
                        selected={row.model.id === model.id}
                        active={index === active}
                        onHover={() => {
                            keyboardRef.current = false;
                            setActive(index);
                        }}
                        onPick={() => pick(row)}
                        onStar={() => toggleStar(row.model.id)}
                    />
                ))}
            </div>

            {/* Fast mode and effort belong to the picked model, not the highlighted one. */}
            {(model.fast || model.efforts.length > 0) && (
                <div className="mt-1 flex flex-col gap-0.5 border-t border-border pt-1">
                    {model.fast && (
                        <FooterRow
                            label="Fast mode"
                            value={fast ? "On" : "Off"}
                            expanded={side === "fast"}
                            onClick={() => onToggleSide("fast")}
                        />
                    )}
                    {model.efforts.length > 0 && (
                        <FooterRow
                            label="Reasoning"
                            value={effort ? effortLabel(effort) : undefined}
                            expanded={side === "effort"}
                            onClick={() => onToggleSide("effort")}
                        />
                    )}
                </div>
            )}
        </div>
    );
}

function FooterRow({
    label,
    value,
    expanded,
    onClick
}: {
    label: string;
    value: string | undefined;
    expanded: boolean;
    onClick: () => void;
}) {
    return (
        <button
            type="button"
            aria-expanded={expanded}
            onClick={onClick}
            className={cn(
                "flex h-8 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-left text-xs text-text outline-none select-none",
                "hover:bg-raised aria-expanded:bg-hover"
            )}
        >
            <span>{label}</span>
            <span className="ml-auto text-muted/75">{value}</span>
            <CaretRightIcon className="size-3 text-muted/75" weight="bold" />
        </button>
    );
}

function ModelRow({
    harness,
    index,
    row,
    selected,
    active,
    onHover,
    onPick,
    onStar
}: {
    harness: string;
    index: number;
    row: Row;
    selected: boolean;
    active: boolean;
    onHover: () => void;
    onPick: () => void;
    onStar: () => void;
}) {
    const { model } = row;
    return (
        <div
            id={`model-row-${index}`}
            data-index={index}
            role="option"
            aria-selected={selected}
            onMouseMove={active ? undefined : onHover}
            onClick={onPick}
            className={cn(
                "flex h-8 shrink-0 cursor-pointer items-center gap-2 rounded-md pr-1 pl-2 select-none",
                "text-text transition-colors duration-100",
                selected ? "bg-hover" : active && "bg-raised"
            )}
        >
            <HarnessIcon harness={harness} className="size-3.5" />
            <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
                <span className="max-w-full shrink-0 truncate text-xs font-medium">{model.name}</span>
                {/* The row under the pointer or the arrow keys says what it is. */}
                {active && model.description && (
                    <span className="min-w-0 truncate text-[11px] text-muted/75">{model.description}</span>
                )}
            </span>
            <button
                type="button"
                aria-label={`${row.starred ? "Unstar" : "Star"} ${model.name}`}
                aria-pressed={row.starred}
                onClick={(event) => {
                    event.stopPropagation();
                    onStar();
                }}
                className={cn(
                    "inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md outline-none",
                    "transition-[background-color,opacity] duration-150 hover:bg-border",
                    // Quiet until the row is hovered or the model is starred.
                    !row.starred && !active && "opacity-0"
                )}
            >
                <StarIcon
                    weight={row.starred ? "fill" : "regular"}
                    className={cn("size-3.5", row.starred ? "text-warning" : "text-muted/75")}
                />
            </button>
        </div>
    );
}
