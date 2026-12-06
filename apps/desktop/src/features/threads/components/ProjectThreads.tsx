import type { Project, Thread } from "@kunecodes/shared";
import { PushPinIcon } from "@phosphor-icons/react";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { samePath } from "@/features/projects/paths";
import { ThreadMenuItems } from "@/features/threads/components/ThreadMenuItems";
import {
    projectNameMatches,
    threadMatches,
    threadTitle
} from "@/features/threads/search";
import {
    openThread,
    type PendingRequest,
    useLiveTurn,
    useThreadLastAt,
    useThreads,
    useThreadStatus
} from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { formatAgo, formatElapsed, useNow } from "@/lib/time";
import { ContextMenu, Tooltip } from "@/ui";

export function ProjectThreads({ project, query }: { project: Project; query: string }) {
    const all = useThreads((s) => s.threads);
    const activeId = useThreads((s) => s.activeId);
    // A project whose name matches shows all its threads.
    const filter = query && !projectNameMatches(project, query) ? query : "";
    const threads = all
        .filter(
            (thread) =>
                samePath(thread.projectPath, project.path) &&
                threadMatches(thread, filter)
        )
        .sort((a, b) => Number(b.pinned) - Number(a.pinned));

    if (threads.length === 0) {
        return (
            <p className="py-1 pl-7 text-xs text-muted/75 select-none">
                No threads yet
            </p>
        );
    }

    return (
        <ul className="flex flex-col gap-0.5 py-0.5">
            {threads.map((thread) => (
                <li key={thread.id}>
                    <ThreadRow
                        thread={thread}
                        active={thread.id === activeId}
                    />
                </li>
            ))}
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
                    onClick={() => openThread(thread.id)}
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
                <ThreadMenuItems thread={thread} />
            </ContextMenu.Content>
        </ContextMenu>
    );
}
