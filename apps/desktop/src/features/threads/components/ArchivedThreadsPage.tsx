import type { Thread } from "@kunecodes/shared";
import { TrashIcon, TrayArrowUpIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { folderName, samePath } from "@/features/projects/paths";
import { useProjects } from "@/features/projects/store";
import { matchesQuery } from "@/features/settings/search";
import { unarchiveThread } from "@/features/threads/actions";
import { DeleteThreadDialog } from "@/features/threads/components/ThreadDialogs";
import { threadTitle } from "@/features/threads/search";
import { useThreads, useThreadLastAt } from "@/features/threads/store";
import { formatAgo, useNow } from "@/lib/time";
import { Button, Modal, Tooltip } from "@/ui";

export const ARCHIVED_LABEL = "Archived threads";

export function filterArchived(threads: Thread[], query: string): Thread[] {
    return threads
        .filter((thread) => thread.archived && matchesQuery(query, [threadTitle(thread), ARCHIVED_LABEL]))
        .sort((a, b) => b.lastAt - a.lastAt);
}

export function ArchivedThreadsPage({ query }: { query: string }) {
    const threads = filterArchived(
        useThreads((s) => s.threads),
        query
    );
    const [deleting, setDeleting] = useState<Thread | null>(null);

    if (threads.length === 0) {
        return <p className="py-10 text-center text-sm text-muted">No archived threads</p>;
    }

    return (
        <>
            <ul className="flex flex-col pt-2">
                {threads.map((thread) => (
                    <ArchivedRow key={thread.id} thread={thread} onDelete={() => setDeleting(thread)} />
                ))}
            </ul>
            <Modal open={deleting !== null} onOpenChange={(open) => !open && setDeleting(null)}>
                <Modal.Content size="sm" showCloseButton={false}>
                    {deleting && <DeleteThreadDialog thread={deleting} close={() => setDeleting(null)} />}
                </Modal.Content>
            </Modal>
        </>
    );
}

function ArchivedRow({ thread, onDelete }: { thread: Thread; onDelete: () => void }) {
    const project = useProjects((s) => s.projects.find((p) => samePath(p.path, thread.projectPath)));
    const lastAt = useThreadLastAt(thread);
    const now = useNow(30_000);

    return (
        <li className="flex items-center gap-3 border-b border-border py-2.5 last:border-b-0">
            <HarnessIcon harness={thread.harness} className="size-4 shrink-0" />
            <div className="min-w-0 flex-1">
                <p className="truncate text-sm text-text">{threadTitle(thread)}</p>
                <p className="truncate text-xs text-muted">
                    {project?.name ?? folderName(thread.projectPath)} · {formatAgo(now - lastAt)}
                </p>
            </div>
            <Tooltip content="Unarchive">
                <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`Unarchive ${threadTitle(thread)}`}
                    onClick={() => unarchiveThread(thread.id)}
                    className="text-muted hover:text-text"
                >
                    <TrayArrowUpIcon />
                </Button>
            </Tooltip>
            <Tooltip content="Delete">
                <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`Delete ${threadTitle(thread)}`}
                    onClick={onDelete}
                    className="text-muted hover:text-danger"
                >
                    <TrashIcon />
                </Button>
            </Tooltip>
        </li>
    );
}
