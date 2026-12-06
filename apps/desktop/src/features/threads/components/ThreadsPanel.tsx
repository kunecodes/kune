import { FolderPlusIcon, MagnifyingGlassIcon, XIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useShortcutText } from "@/features/keybindings/bindings";
import { samePath } from "@/features/projects/paths";
import { addProject, useProjects } from "@/features/projects/store";
import { ProjectGroup } from "@/features/threads/components/ProjectGroup";
import { ThreadRowsSkeleton } from "@/features/threads/components/ProjectThreads";
import {
    normalizeQuery,
    projectNameMatches,
    threadMatches
} from "@/features/threads/search";
import { useThreads } from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { Button, Input, Skeleton, Tooltip } from "@/ui";

export function ThreadsPanel() {
    const addShortcut = useShortcutText("project.add");
    const [search, setSearch] = useState("");

    return (
        <div className="flex h-full flex-col">
            <header className="flex h-9 shrink-0 items-center gap-1 px-1.5">
                <Input.Group size="xs" className="flex-1">
                    <Input.Addon>
                        <MagnifyingGlassIcon />
                    </Input.Addon>
                    <Input
                        value={search}
                        onValueChange={setSearch}
                        onKeyDown={(event) => {
                            if (event.key === "Escape") setSearch("");
                        }}
                        placeholder="Search threads"
                        aria-label="Search threads"
                        spellCheck={false}
                    />
                    {search && (
                        <Input.Addon>
                            <Button
                                variant="ghost"
                                size="icon-xs"
                                aria-label="Clear search"
                                onClick={() => setSearch("")}
                                className="size-5 text-muted hover:text-text"
                            >
                                <XIcon />
                            </Button>
                        </Input.Addon>
                    )}
                </Input.Group>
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
                <ProjectList query={normalizeQuery(search)} />
            </div>
        </div>
    );
}

function ProjectList({ query }: { query: string }) {
    const projects = useProjects((s) => s.projects);
    const loaded = useProjects((s) => s.loaded);
    const threads = useThreads((s) => s.threads);

    if (!loaded) {
        return (
            <Skeleton.Delay>
                <ProjectListSkeleton />
            </Skeleton.Delay>
        );
    }
    if (projects.length === 0) return <EmptyProjects />;

    const visible = query
        ? projects.filter(
              (project) =>
                  projectNameMatches(project, query) ||
                  threads.some(
                      (thread) =>
                          samePath(thread.projectPath, project.path) &&
                          threadMatches(thread, query)
                  )
          )
        : projects;

    if (visible.length === 0) {
        return (
            <p className="px-4 pt-6 text-center text-xs text-muted select-none">
                No matching threads
            </p>
        );
    }

    return (
        <ul className="flex flex-col gap-0.5 px-1.5 pb-2">
            {visible.map((project) => (
                <ProjectGroup key={project.id} project={project} query={query} />
            ))}
        </ul>
    );
}

function ProjectListSkeleton() {
    return (
        <ul aria-busy aria-label="Loading projects" className="flex flex-col gap-0.5 px-1.5 pb-2">
            {["w-1/3", "w-2/5"].map((width, i) => (
                <li key={i}>
                    <div className="flex h-7 items-center gap-1.5 pr-7 pl-1.5">
                        <Skeleton className="size-4 rounded-sm" />
                        <Skeleton className={cn("h-3 rounded-sm", width)} />
                    </div>
                    <ThreadRowsSkeleton count={3 - i} />
                </li>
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
