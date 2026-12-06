import type { Project, Thread } from "@kunecodes/shared";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { samePath } from "@/features/projects/paths";
import { ThreadMenuItems } from "@/features/threads/components/ThreadMenuItems";
import {
    openThread,
    useThreadLastAt,
    useThreads,
    useThreadStatus
} from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { formatAgo, useNow } from "@/lib/time";
import { ContextMenu } from "@/ui";

export function ProjectThreads({ project }: { project: Project }) {
    const all = useThreads((s) => s.threads);
    const activeId = useThreads((s) => s.activeId);
    const threads = all.filter((thread) =>
        samePath(thread.projectPath, project.path)
    );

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

function ThreadRow({ thread, active }: { thread: Thread; active: boolean }) {
    const status = useThreadStatus(thread.id);
    const lastAt = useThreadLastAt(thread);
    const now = useNow(30_000);

    return (
        <ContextMenu>
            <ContextMenu.Trigger>
                <button
                    type="button"
                    onClick={() => openThread(thread.id)}
                    data-active={active || undefined}
                    className={cn(
                        "flex h-7 w-full min-w-0 items-center gap-1.5 rounded-md pr-2 pl-1.5 text-left text-base text-muted",
                        "transition-[color,background-color] hover:bg-raised hover:text-text",
                        "data-active:bg-raised data-active:text-text"
                    )}
                >
                    <span className="flex size-4 shrink-0 items-center justify-center">
                        <HarnessIcon harness={thread.harness} className="size-3" />
                    </span>
                    <span className="min-w-0 flex-1 truncate">
                        {thread.title ?? "New thread"}
                    </span>
                    {status === "running" && (
                        <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-muted" />
                    )}
                    {status === "unread" && (
                        <span className="size-1.5 shrink-0 rounded-full bg-accent" />
                    )}
                    <time
                        dateTime={new Date(lastAt).toISOString()}
                        className="shrink-0 text-xs text-muted/75 tabular-nums"
                    >
                        {formatAgo(now - lastAt)}
                    </time>
                </button>
            </ContextMenu.Trigger>
            <ContextMenu.Content>
                <ThreadMenuItems thread={thread} />
            </ContextMenu.Content>
        </ContextMenu>
    );
}
