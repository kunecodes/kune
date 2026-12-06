import type { ReactNode } from "react";
import { CaretDownIcon, type Icon } from "@phosphor-icons/react";
import type { Openness } from "@/features/shelf/Shelf";
import { cn } from "@/lib/cn";
import { Collapsible } from "@/ui";

// Lines up with an open item's title: past the row's 16px glyph.
export const shelfBodyClassName = "pt-0.5 pr-2.5 pl-8.5";

export const shelfActionsClassName =
    "flex flex-wrap items-center justify-end gap-1.5 pt-3 pr-1.5 pb-1.5 pl-8.5";

export const shelfBoxClassName =
    "overflow-auto rounded-lg border border-border bg-bg text-text";

export const shelfTabClassName = cn(
    "inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 text-sm font-medium whitespace-nowrap outline-none select-none",
    "transition-colors duration-150 hover:text-text focus-visible:bg-raised focus-visible:text-text"
);

const glyphClassName = "grid w-4 shrink-0 place-items-center text-muted";

export interface ShelfItemProps {
    icon: Icon;
    // What it is, muted ("Run command").
    label: string;
    // What it's about, shown while folded ("bun run build").
    summary?: string;
    // Small text on the folded row's right ("2/5").
    meta?: ReactNode;
    // What opening it is for ("Review"); without one the row shows a caret.
    action?: string;
    // The open header; defaults to the label.
    title?: ReactNode;
    openness: Openness;
    children: ReactNode;
}

// One item on the shelf. Folded it's a single clickable row; open, its title
// takes the row and its children show below.
export function ShelfItem({
    icon: Icon,
    label,
    summary,
    meta,
    action,
    title,
    openness: { open, onOpenChange },
    children
}: ShelfItemProps) {
    return (
        <Collapsible
            open={open}
            onOpenChange={onOpenChange}
            className={cn(
                "relative not-first:mt-1 not-first:pt-1",
                "not-first:before:absolute not-first:before:inset-x-2.5 not-first:before:top-0 not-first:before:h-px not-first:before:bg-border"
            )}
        >
            {open ? (
                <div className="flex items-start gap-2 pr-1 pl-2.5">
                    <span className={cn(glyphClassName, "h-8")}>
                        <Icon className="size-4" />
                    </span>
                    {title ?? <ShelfTitle>{label}</ShelfTitle>}
                    <Collapsible.Trigger
                        showIcon={false}
                        aria-label="Fold"
                        className="mt-0.5 grid size-7 shrink-0 place-items-center rounded-md text-muted hover:bg-raised hover:text-text focus-visible:bg-raised focus-visible:outline-none"
                    >
                        <CaretDownIcon className="size-3.5" />
                    </Collapsible.Trigger>
                </div>
            ) : (
                <Collapsible.Trigger
                    showIcon={false}
                    className={cn(
                        "group/row flex h-8 w-full min-w-0 items-center gap-2 rounded-lg pr-1 pl-2.5 text-left text-base font-normal",
                        "focus-visible:bg-raised/60 focus-visible:outline-none"
                    )}
                >
                    <span className={glyphClassName}>
                        <Icon className="size-4" />
                    </span>
                    <span
                        className={cn(
                            "truncate text-muted",
                            summary ? "max-w-[45%] shrink-0" : "min-w-0 flex-1"
                        )}
                    >
                        {label}
                    </span>
                    {summary && (
                        <span className="min-w-0 flex-1 truncate font-medium text-text">
                            {summary}
                        </span>
                    )}
                    {meta && (
                        <span className="shrink-0 text-sm text-muted tabular">
                            {meta}
                        </span>
                    )}
                    {action ? (
                        <span
                            className={cn(
                                "inline-flex h-6 shrink-0 items-center rounded-md px-2 text-sm font-medium text-muted transition-colors duration-150",
                                "group-hover/row:bg-raised group-hover/row:text-text group-focus-visible/row:bg-raised group-focus-visible/row:text-text"
                            )}
                        >
                            {action}
                        </span>
                    ) : (
                        <span className="grid size-7 shrink-0 place-items-center text-muted transition-colors group-hover/row:text-text">
                            <CaretDownIcon className="size-3.5 -rotate-90" />
                        </span>
                    )}
                </Collapsible.Trigger>
            )}
            <Collapsible.Panel>{children}</Collapsible.Panel>
        </Collapsible>
    );
}

export function ShelfTitle({ children }: { children: ReactNode }) {
    return (
        <span className="min-w-0 flex-1 py-1.5 leading-5 wrap-anywhere whitespace-pre-wrap text-text">
            {children}
        </span>
    );
}
