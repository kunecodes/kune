import type { Project } from "@kunecodes/shared";
import {
    CaretRightIcon,
    FolderPlusIcon,
    NotePencilIcon
} from "@phosphor-icons/react";
import { ProjectIcon } from "@/features/projects/components/ProjectIcon";
import { ProjectMenuItems } from "@/features/projects/components/ProjectMenuItems";
import { addProject, useProjects } from "@/features/projects/store";
import { useShortcutText } from "@/features/keybindings/bindings";
import { ProjectThreads } from "@/features/threads/components/ProjectThreads";
import { newThread } from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { Button, Collapsible, ContextMenu, Tooltip } from "@/ui";

export function ProjectList() {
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

function ProjectGroup({ project }: { project: Project }) {
    const open = useProjects((s) => !s.collapsed[project.id]);
    const missing = useProjects((s) => s.missing[project.id] ?? false);
    const setCollapsed = useProjects((s) => s.setCollapsed);
    const select = useProjects((s) => s.select);

    return (
        <li>
            <Collapsible
                open={open}
                onOpenChange={(next) => setCollapsed(project.id, !next)}
            >
                <ContextMenu>
                    <ContextMenu.Trigger className="group/project relative flex items-center">
                        <Collapsible.Trigger
                            showIcon={false}
                            className={cn(
                                "flex h-7 w-full min-w-0 gap-1.5 rounded-md pr-7 pl-1.5 text-left text-base font-normal text-muted",
                                "transition-[color,background-color] hover:bg-raised hover:text-text",
                                "focus-visible:bg-raised focus-visible:text-text focus-visible:outline-none"
                            )}
                        >
                            <Tooltip
                                content="Folder not found"
                                disabled={!missing}
                            >
                                <span className="relative flex size-4 shrink-0 items-center justify-center">
                                    <ProjectIcon
                                        id={project.id}
                                        className="size-4 group-hover/project:opacity-0 group-focus-visible/collapsible:opacity-0"
                                    />
                                    <CaretRightIcon
                                        weight="bold"
                                        className={cn(
                                            "absolute size-3 opacity-0 transition-transform motion-reduce:transition-none",
                                            "group-hover/project:opacity-100 group-focus-visible/collapsible:opacity-100",
                                            "group-data-panel-open/collapsible:rotate-90"
                                        )}
                                    />
                                </span>
                            </Tooltip>
                            <span
                                className={cn(
                                    "min-w-0 flex-1 truncate",
                                    missing &&
                                        "line-through decoration-muted/60"
                                )}
                            >
                                {project.name}
                            </span>
                        </Collapsible.Trigger>
                        {!missing && (
                            <Tooltip content="New thread">
                                <Button
                                    variant="ghost"
                                    size="icon-xs"
                                    aria-label={`New thread in ${project.name}`}
                                    onClick={() => {
                                        select(project.id);
                                        newThread();
                                    }}
                                    className="absolute right-0.5 size-6 text-muted opacity-0 group-hover/project:opacity-100 focus-visible:opacity-100 hover:bg-hover hover:text-text"
                                >
                                    <NotePencilIcon />
                                </Button>
                            </Tooltip>
                        )}
                    </ContextMenu.Trigger>
                    <ContextMenu.Content>
                        <ProjectMenuItems project={project} missing={missing} />
                    </ContextMenu.Content>
                </ContextMenu>
                <Collapsible.Panel>
                    <ProjectThreads project={project} />
                </Collapsible.Panel>
            </Collapsible>
        </li>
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
