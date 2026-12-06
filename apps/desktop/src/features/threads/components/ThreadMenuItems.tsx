import type { Thread } from "@kunecodes/shared";
import { CopyIcon } from "@phosphor-icons/react";
import { writeClipboard } from "@/lib/clipboard";
import { ContextMenu } from "@/ui";

export function ThreadMenuItems({ thread }: { thread: Thread }) {
    return (
        <ContextMenu.Item onClick={() => void writeClipboard(thread.id)}>
            <CopyIcon />
            Copy thread ID
        </ContextMenu.Item>
    );
}
