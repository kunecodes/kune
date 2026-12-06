import { Collapsible } from "@base-ui/react/collapsible";
import { CaretRightIcon, WarningCircleIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { Markdown } from "@/features/threads/components/Markdown";
import { PermissionRecord } from "@/features/threads/components/PermissionRecord";
import { QuestionsRecord } from "@/features/threads/components/QuestionsRecord";
import { ThoughtIcon } from "@/features/threads/components/ThoughtIcon";
import { CopyAction, Note, panelClassName } from "@/features/threads/components/timeline/Line";
import { Subagents } from "@/features/threads/components/timeline/Subagents";
import { Lines } from "@/features/threads/components/timeline/ToolLines";
import { type Item, toItems } from "@/features/threads/items";
import type { Turn } from "@/features/threads/timeline";
import { cn } from "@/lib/cn";
import { formatElapsed, useNow } from "@/lib/time";

const STACK = "flex flex-col gap-3";

// First sentence in red, the rest quiet.
function ErrorLine({ text }: { text: string }) {
    const end = /[.!?](?=\s)/.exec(text);
    const title = end ? text.slice(0, end.index + 1) : text;
    const rest = end ? text.slice(end.index + 1).trim() : "";
    return (
        <div className="flex items-start gap-2 py-[3px] text-base">
            <WarningCircleIcon weight="fill" className="mt-[3px] size-3.5 shrink-0 text-danger" />
            <p className="min-w-0 break-words whitespace-pre-wrap text-muted">
                <span className="text-danger">{title}</span>
                {rest && ` ${rest}`}
            </p>
        </div>
    );
}

function ItemView({ item, live }: { item: Item; live: boolean }) {
    switch (item.kind) {
        case "lines":
            return (
                <div className="flex flex-col">
                    <Lines lines={item.lines} live={live} />
                </div>
            );
        case "agents":
            return <Subagents tools={item.tools} live={live} />;
        case "text":
            return <Markdown text={item.block.text} className="text-md leading-6 text-text" />;
        case "error":
            return <ErrorLine text={item.block.text} />;
        case "questions":
            return <QuestionsRecord block={item.block} />;
        case "permission":
            return <PermissionRecord block={item.block} />;
    }
}

const isWork = (item: Item) => item.kind === "lines" || item.kind === "agents";

// What stays in view when a turn's work folds: what the agent asked.
const isKept = (item: Item) => item.kind === "questions" || item.kind === "permission";

// A stretch of a finished turn: items that stay in view, then the work after them that folds.
type Section = { lead: Item[]; work: Item[] };

function toSections(items: Item[]): Section[] {
    const sections: Section[] = [{ lead: [], work: [] }];
    for (const item of items) {
        const current = sections.at(-1)!;
        if (!isKept(item)) current.work.push(item);
        else if (current.work.length) sections.push({ lead: [item], work: [] });
        else current.lead.push(item);
    }
    return sections;
}

// Under a running turn from its first moment to its last, so a gap between calls changes a word rather than a row.
function StatusRow({ since, waiting }: { since?: number; waiting: boolean }) {
    const now = useNow();
    return (
        <div className="flex h-[26px] items-center gap-2 text-base">
            <ThoughtIcon className="size-3.5 shrink-0 text-muted/70" />
            <span className={cn("shrink-0 text-muted", !waiting && "shimmer")}>
                {waiting ? "Waiting for you" : "Working"}
            </span>
            {since ? <Note>{formatElapsed(now - since)}</Note> : null}
        </div>
    );
}

function workedLabel(turn: Turn): string {
    const start = turn.prompt?.at ?? turn.parts[0]?.at;
    const took = start && turn.done?.at ? formatElapsed(turn.done.at - start) : undefined;
    if (turn.done?.status === "interrupted") return took ? `Stopped after ${took}` : "Stopped";
    return took ? `Worked for ${took}` : "Worked";
}

const headerClassName = "flex h-6 max-w-full items-center gap-1.5 text-left text-base text-muted/85 tabular";

// What the agent did and said in one turn. While it runs, a status row sits under it;
// once done, its work folds behind "Worked for …", leaving the answer and what it asked on the way.
export function AssistantTurn({ turn, live }: { turn: Turn; live: boolean }) {
    const items = toItems(turn.parts, live);
    const [open, setOpen] = useState(false);

    if (live) {
        const waiting = turn.parts.some((p) => (p.kind === "permission" || p.kind === "questions") && p.open);
        return (
            <div className={STACK}>
                {items.map((item) => (
                    <ItemView key={item.key} item={item} live />
                ))}
                <StatusRow since={turn.prompt?.at || turn.parts[0]?.at} waiting={waiting} />
            </div>
        );
    }

    const foldEnd = items.findLastIndex(isWork);
    const answer = items.slice(foldEnd + 1);
    const answerText = answer.flatMap((item) => (item.kind === "text" ? [item.block.text] : [])).join("\n\n");
    const stopped = turn.done?.status === "interrupted";
    const itemViews = (list: Item[]) => list.map((item) => <ItemView key={item.key} item={item} live={false} />);

    if (foldEnd < 0) {
        const lead = items.findIndex((item) => !isKept(item));
        const leadCount = lead < 0 ? items.length : lead;
        return (
            <div className={STACK}>
                {itemViews(items.slice(0, leadCount))}
                {stopped && (
                    <div className="border-b border-border pb-2">
                        <div className={headerClassName}>{workedLabel(turn)}</div>
                    </div>
                )}
                {itemViews(items.slice(leadCount))}
                {answerText && (
                    <div className="-mt-1 flex h-6 items-center">
                        <CopyAction label="Copy reply" text={answerText} />
                    </div>
                )}
            </div>
        );
    }

    // Each section folds on its own, but they open and close together, as one fold.
    return (
        <div className={STACK}>
            {toSections(items.slice(0, foldEnd + 1)).map((section, i) => (
                <Collapsible.Root key={i} open={open} onOpenChange={setOpen} className="flex flex-col">
                    {section.lead.length > 0 && <div className={cn(STACK, i === 0 && "pb-3")}>{itemViews(section.lead)}</div>}
                    {i === 0 && (
                        <div className="border-b border-border pb-2">
                            <Collapsible.Trigger className={cn(headerClassName, "group/header cursor-pointer outline-none transition-colors hover:text-text/80")}>
                                {workedLabel(turn)}
                                <CaretRightIcon
                                    weight="bold"
                                    className="size-3 shrink-0 opacity-80 transition-transform duration-200 group-data-panel-open/header:rotate-90"
                                />
                            </Collapsible.Trigger>
                        </div>
                    )}
                    {section.work.length > 0 && (
                        <Collapsible.Panel className={cn(panelClassName, "-mx-2 px-2")}>
                            <div className={cn(STACK, "pt-3")}>{itemViews(section.work)}</div>
                        </Collapsible.Panel>
                    )}
                </Collapsible.Root>
            ))}
            {itemViews(answer)}
            {answerText && (
                <div className="-mt-1 flex h-6 items-center">
                    <CopyAction label="Copy reply" text={answerText} />
                </div>
            )}
        </div>
    );
}
