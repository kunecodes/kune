import { FolderPlusIcon } from "@phosphor-icons/react";
import { useShortcutText } from "@/features/keybindings/bindings";
import { addProject, useProjects } from "@/features/projects/store";
import { ProjectGroup } from "@/features/threads/components/ProjectGroup";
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

function ProjectList() {
    const projects = useProjects((s) => s.projects);
    const loaded = useProjects((s) => s.loaded);

    if (!loaded) return null;
    if (projects.length === 0) return <EmptyProjects />;

    return (
        <ul className="flex flex-col gap-0.5 px-1.5 pb-2">
            {projects.map((project) => (
                <ProjectGroup key={project.id} project={project} />
            ))}
        </ul>
    );
}

function EmptyProjects() {
    const shortcut = useShortcutText("project.add");

    return (
        <div className="flex flex-col items-center gap-3 px-4 pt-10 text-center">
            <p className="text-xs text-muted">
                Add a project folder to start a thread in it.
            </p>
            <Tooltip content="Add project" shortcut={shortcut}>
                <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => void addProject()}
                >
                    <FolderPlusIcon />
                    Add project
                </Button>
            </Tooltip>
        </div>
    );
}
