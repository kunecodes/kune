import type { Thread } from "@kunecodes/shared";
import { CopyIcon, PushPinIcon, PushPinSlashIcon } from "@phosphor-icons/react";
import { setPinned } from "@/features/threads/store";
import { writeClipboard } from "@/lib/clipboard";
import { ContextMenu } from "@/ui";

export function ThreadMenuItems({ thread }: { thread: Thread }) {
    return (
        <>
            <ContextMenu.Item onClick={() => void setPinned(thread.id, !thread.pinned)}>
                {thread.pinned ? <PushPinSlashIcon /> : <PushPinIcon />}
                {thread.pinned ? "Unpin thread" : "Pin thread"}
            </ContextMenu.Item>
            <ContextMenu.Separator />
            <ContextMenu.Item onClick={() => void writeClipboard(thread.id)}>
                <CopyIcon />
                Copy thread ID
            </ContextMenu.Item>
        </>
    );
}
