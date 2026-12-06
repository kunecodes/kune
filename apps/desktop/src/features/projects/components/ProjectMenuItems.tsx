import type { Project } from "@kunecodes/shared";
import { CopyIcon, FolderOpenIcon, NotePencilIcon, TrashIcon } from "@phosphor-icons/react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { useProjects } from "@/features/projects/store";
import { writeClipboard } from "@/lib/clipboard";
import { isMac, isTauri, isWindows } from "@/lib/platform";
import { ContextMenu } from "@/ui";

const REVEAL_LABEL = isMac ? "Reveal in Finder" : isWindows ? "Show in File Explorer" : "Show in file manager";

export function ProjectMenuItems({
    project,
    missing,
    onNewThread
}: {
    project: Project;
    missing: boolean;
    onNewThread: () => void;
}) {
    return (
        <>
            <ContextMenu.Item disabled={missing} onClick={onNewThread}>
                <NotePencilIcon />
                New thread
            </ContextMenu.Item>
            <ContextMenu.Separator />
            <ContextMenu.Item
                disabled={missing || !isTauri}
                onClick={() => void revealItemInDir(project.path).catch((err) => console.error("reveal failed", err))}
            >
                <FolderOpenIcon />
                {REVEAL_LABEL}
            </ContextMenu.Item>
            <ContextMenu.Item onClick={() => void writeClipboard(project.path)}>
                <CopyIcon />
                Copy path
            </ContextMenu.Item>
            <ContextMenu.Separator />
            <ContextMenu.Item variant="destructive" onClick={() => useProjects.getState().remove(project.id)}>
                <TrashIcon />
                Remove project
            </ContextMenu.Item>
        </>
    );
}
