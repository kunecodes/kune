import type { Project, Thread } from "@kunecodes/shared";
import { ArrowSquareOutIcon, PushPinIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { samePath } from "@/features/projects/paths";
import { ThreadMenuItems } from "@/features/threads/components/ThreadMenuItems";
import {
    projectNameMatches,
    threadMatches,
    threadTitle
} from "@/features/threads/search";
import { openThread } from "@/features/navigation/store";
import {
    type PendingRequest,
    useLiveTurn,
    useThreadLastAt,
    useThreads,
    useThreadStatus
} from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { formatAgo, formatElapsed, useNow } from "@/lib/time";
import { ContextMenu, Skeleton, Tooltip } from "@/ui";

const TITLE_WIDTHS = ["w-3/5", "w-4/5", "w-1/2", "w-2/3"];
const VISIBLE_THREADS = 8;

export function ThreadRowsSkeleton({ count = 2 }: { count?: number }) {
    return (
        <ul aria-busy aria-label="Loading threads" className="flex flex-col gap-0.5 py-0.5">
            {Array.from({ length: count }, (_, i) => (
                <li key={i} className="flex h-7 items-center gap-1.5 pr-2 pl-1.5">
                    <span className="flex size-4 shrink-0 items-center justify-center">
                        <Skeleton className="size-3 rounded-sm" />
                    </span>
                    <span className="min-w-0 flex-1">
                        <Skeleton
                            className={cn("h-2.5 rounded-sm", TITLE_WIDTHS[i % TITLE_WIDTHS.length])}
                        />
                    </span>
                    <Skeleton className="h-2.5 w-5 rounded-sm" />
                </li>
            ))}
        </ul>
    );
}

export function ProjectThreads({ project, query }: { project: Project; query: string }) {
    const all = useThreads((s) => s.threads);
    const loaded = useThreads((s) => s.loaded);
    const activeId = useThreads((s) => s.activeId);
    // A project whose name matches shows all its threads.
    const filter = query && !projectNameMatches(project, query) ? query : "";
    const [showAll, setShowAll] = useState(false);
    const threads = all
        .filter(
            (thread) =>
                !thread.archived &&
                samePath(thread.projectPath, project.path) &&
                threadMatches(thread, filter)
        )
        .sort((a, b) => Number(b.pinned) - Number(a.pinned));
    const collapsible = !filter && threads.length > VISIBLE_THREADS;
    const shown =
        collapsible && !showAll
            ? threads.filter((thread, i) => i < VISIBLE_THREADS || thread.id === activeId)
            : threads;

    if (!loaded && threads.length === 0) {
        return (
            <Skeleton.Delay>
                <ThreadRowsSkeleton />
            </Skeleton.Delay>
        );
    }

    if (threads.length === 0) {
        return (
            <p className="py-1 pl-7 text-xs text-muted/75 select-none">
                No threads yet
            </p>
        );
    }

    return (
        <ul className="flex flex-col gap-0.5 py-0.5">
            {shown.map((thread) => (
                <li key={thread.id}>
                    <ThreadRow
                        thread={thread}
                        active={thread.id === activeId}
                    />
                </li>
            ))}
            {collapsible && (
                <li>
                    <button
                        type="button"
                        onClick={() => setShowAll(!showAll)}
                        className="flex h-6 cursor-pointer items-center rounded-md pr-2 pl-7 text-xs text-muted/75 transition-colors hover:text-text"
                    >
                        {showAll ? "Show less" : `Show ${threads.length - shown.length} more`}
                    </button>
                </li>
            )}
        </ul>
    );
}

function waitingLabel(pending: PendingRequest[]): string {
    const first = pending[0];
    const more = pending.length > 1 ? ` (+${pending.length - 1} more)` : "";
    if (first?.kind === "permission") return `Needs permission: ${first.tool}${more}`;
    return `Has a question for you${more}`;
}

function ThreadRow({ thread, active }: { thread: Thread; active: boolean }) {
    const status = useThreadStatus(thread.id);
    const live = useLiveTurn(thread.id);
    const lastAt = useThreadLastAt(thread);
    const now = useNow(live ? 1000 : 30_000);

    return (
        <ContextMenu>
            <ContextMenu.Trigger>
                <button
                    type="button"
                    onClick={(event) =>
                        openThread(thread.id, { newTab: event.ctrlKey || event.metaKey })
                    }
                    onMouseDown={(event) => {
                        if (event.button === 1) event.preventDefault();
                    }}
                    onAuxClick={(event) => {
                        if (event.button === 1) openThread(thread.id, { newTab: true });
                    }}
                    data-active={active || undefined}
                    className={cn(
                        "flex h-7 w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md pr-2 pl-1.5 text-left text-sm text-muted",
                        "transition-[color,background-color] hover:bg-raised hover:text-text",
                        "data-active:bg-raised data-active:text-text"
                    )}
                >
                    <span className="flex size-4 shrink-0 items-center justify-center">
                        <HarnessIcon harness={thread.harness} className="size-3" />
                    </span>
                    <span
                        className={cn(
                            "min-w-0 flex-1 truncate",
                            // The shimmer highlight is text-colored, so it'd vanish on a hovered or active row.
                            status === "running" && "shimmer text-muted"
                        )}
                    >
                        {threadTitle(thread)}
                    </span>
                    {thread.pinned && (
                        <PushPinIcon
                            weight="fill"
                            aria-label="Pinned"
                            className="size-3 shrink-0 text-muted/75"
                        />
                    )}
                    {status === "unread" && (
                        <span className="size-1.5 shrink-0 rounded-full bg-accent" />
                    )}
                    {status === "input" && live ? (
                        <Tooltip content={waitingLabel(live.pending)}>
                            <span className="shrink-0 text-xs font-medium text-warning">
                                Needs input
                            </span>
                        </Tooltip>
                    ) : live ? (
                        <span className="shrink-0 text-xs text-muted/75 tabular-nums">
                            {formatElapsed(now - live.since)}
                        </span>
                    ) : (
                        <time
                            dateTime={new Date(lastAt).toISOString()}
                            className="shrink-0 text-xs text-muted/75 tabular-nums"
                        >
                            {formatAgo(now - lastAt)}
                        </time>
                    )}
                </button>
            </ContextMenu.Trigger>
            <ContextMenu.Content>
                <ContextMenu.Item onClick={() => openThread(thread.id, { newTab: true })}>
                    <ArrowSquareOutIcon />
                    Open in new tab
                </ContextMenu.Item>
                <ContextMenu.Separator />
                <ThreadMenuItems thread={thread} />
            </ContextMenu.Content>
        </ContextMenu>
    );
}
