import { FolderPlusIcon } from "@phosphor-icons/react";
import { ProjectList } from "@/features/projects/components/ProjectList";
import { addProject } from "@/features/projects/store";
import { useShortcutText } from "@/features/keybindings/bindings";
import { Button, Tooltip } from "@/ui";

export function ThreadsPanel() {
    const addShortcut = useShortcutText("project.add");

    return (
        <div className="flex h-full flex-col">
            <header className="flex h-9 shrink-0 items-center justify-end pr-1.5">
                <Tooltip content="Add project" shortcut={addShortcut}>
                    <Button
                        variant="ghost"
                        size="icon-xs"
                        aria-label="Add project"
                        onClick={() => void addProject()}
                        className="size-6 text-muted hover:text-text"
                    >
                        <FolderPlusIcon />
                    </Button>
                </Tooltip>
            </header>
            <div className="min-h-0 flex-1 overflow-y-auto">
                <ProjectList />
            </div>
        </div>
    );
}
