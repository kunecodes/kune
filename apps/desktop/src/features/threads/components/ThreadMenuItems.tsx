import type { Thread } from "@kunecodes/shared";
import {
    ArchiveIcon,
    CopyIcon,
    PencilSimpleIcon,
    PushPinIcon,
    PushPinSlashIcon,
    TrashIcon,
    TrayArrowUpIcon
} from "@phosphor-icons/react";
import { archiveThread, togglePinned, unarchiveThread } from "@/features/threads/actions";
import { DeleteThreadDialog, RenameThreadDialog } from "@/features/threads/components/ThreadDialogs";
import { writeClipboard } from "@/lib/clipboard";
import { ContextMenu, useModalStack } from "@/ui";

export function ThreadMenuItems({ thread }: { thread: Thread }) {
    const modals = useModalStack();

    return (
        <>
            <ContextMenu.Item onClick={() => togglePinned(thread.id, !thread.pinned)}>
                {thread.pinned ? <PushPinSlashIcon /> : <PushPinIcon />}
                {thread.pinned ? "Unpin thread" : "Pin thread"}
            </ContextMenu.Item>
            <ContextMenu.Item
                onClick={() =>
                    modals.open({
                        size: "sm",
                        content: ({ close }) => <RenameThreadDialog thread={thread} close={close} />
                    })
                }
            >
                <PencilSimpleIcon />
                Rename thread
            </ContextMenu.Item>
            {thread.archived ? (
                <ContextMenu.Item onClick={() => unarchiveThread(thread.id)}>
                    <TrayArrowUpIcon />
                    Unarchive thread
                </ContextMenu.Item>
            ) : (
                <ContextMenu.Item onClick={() => archiveThread(thread.id)}>
                    <ArchiveIcon />
                    Archive thread
                </ContextMenu.Item>
            )}
            <ContextMenu.Separator />
            <ContextMenu.Item onClick={() => void writeClipboard(thread.id)}>
                <CopyIcon />
                Copy thread ID
            </ContextMenu.Item>
            <ContextMenu.Separator />
            <ContextMenu.Item
                variant="destructive"
                onClick={() =>
                    modals.open({
                        size: "sm",
                        showCloseButton: false,
                        content: ({ close }) => <DeleteThreadDialog thread={thread} close={close} />
                    })
                }
            >
                <TrashIcon />
                Delete thread
            </ContextMenu.Item>
        </>
    );
}
