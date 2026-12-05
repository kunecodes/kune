import type { Project } from "@kunecodes/shared";
import { samePath } from "@/features/projects/paths";
import { openThread, useThreads } from "@/features/threads/store";
import { cn } from "@/lib/cn";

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
                    <button
                        type="button"
                        onClick={() => openThread(thread.id)}
                        data-active={thread.id === activeId || undefined}
                        className={cn(
                            "flex h-7 w-full min-w-0 items-center rounded-md pr-2 pl-7 text-left text-base text-muted",
                            "transition-[color,background-color] hover:bg-raised hover:text-text",
                            "data-active:bg-raised data-active:text-text"
                        )}
                    >
                        <span className="truncate">
                            {thread.title ?? "New thread"}
                        </span>
                    </button>
                </li>
            ))}
        </ul>
    );
}
