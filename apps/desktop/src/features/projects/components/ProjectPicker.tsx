import type { Project } from "@kunecodes/shared";
import { type KeyboardEvent, useLayoutEffect, useRef, useState } from "react";
import { CaretDownIcon, CheckIcon, FolderPlusIcon, MagnifyingGlassIcon } from "@phosphor-icons/react";
import { ProjectIcon } from "@/features/projects/components/ProjectIcon";
import { tildePath } from "@/features/projects/paths";
import { addProject, useProjects, useSelectedProject } from "@/features/projects/store";
import { cn } from "@/lib/cn";
import { Popover, Skeleton } from "@/ui";

const ROW_PITCH = 34;
const VISIBLE_ROWS = 7;
const SEARCH_ID = "project-picker-search";

const triggerClass = cn(
    "inline-flex h-7 max-w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-xs text-muted outline-none select-none",
    "transition-colors duration-150 hover:bg-hover hover:text-text focus-visible:bg-hover focus-visible:text-text",
    "data-popup-open:bg-hover data-popup-open:text-text"
);

export function ProjectPicker() {
    const loaded = useProjects((s) => s.loaded);
    const selected = useSelectedProject();
    const [open, setOpen] = useState(false);

    if (!loaded) {
        return (
            <span role="status" aria-label="Loading projects" className="flex h-7 items-center gap-1.5 px-2.5">
                <Skeleton className="size-3.5 rounded-sm" />
                <Skeleton className="h-3 w-24 rounded-sm" />
            </span>
        );
    }

    if (!selected) {
        return (
            <button type="button" className={triggerClass} onClick={() => void addProject()}>
                <FolderPlusIcon className="size-3.5 shrink-0" />
                Add a project to work in
            </button>
        );
    }

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <Popover.Trigger aria-label={`Project: ${selected.name}`} className={triggerClass}>
                <ProjectIcon id={selected.id} className="size-3.5" />
                <span className="truncate">{selected.name}</span>
                <CaretDownIcon
                    weight="bold"
                    className={cn("size-2.5 shrink-0 opacity-60 transition-transform duration-150", open && "rotate-180")}
                />
            </Popover.Trigger>
            <Popover.Content
                side="bottom"
                align="start"
                sideOffset={6}
                collisionPadding={12}
                initialFocus={() => document.getElementById(SEARCH_ID)}
                aria-label="Choose a project"
                className="w-64 gap-0 overflow-hidden p-1 shadow-shadow/40 duration-150 ease-out"
            >
                <ProjectList selected={selected} onDone={() => setOpen(false)} />
            </Popover.Content>
        </Popover>
    );
}

function ProjectList({ selected, onDone }: { selected: Project; onDone: () => void }) {
    const projects = useProjects((s) => s.projects);
    const missing = useProjects((s) => s.missing);
    const home = useProjects((s) => s.home);
    const [query, setQuery] = useState("");
    const listRef = useRef<HTMLDivElement>(null);
    const keyboardRef = useRef(false);

    const q = query.trim().toLowerCase();
    const shown = q
        ? projects.filter((p) => `${p.name} ${p.path}`.toLowerCase().includes(q))
        : projects;
    const [active, setActive] = useState(() => Math.max(0, shown.findIndex((p) => p.id === selected.id)));

    useLayoutEffect(() => {
        if (!keyboardRef.current) return;
        listRef.current?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
    }, [active]);

    useLayoutEffect(() => {
        const index = projects.findIndex((p) => p.id === selected.id);
        if (index >= VISIBLE_ROWS - 1 && listRef.current) {
            listRef.current.scrollTop = (index - Math.floor(VISIBLE_ROWS / 2)) * ROW_PITCH;
        }
        // Once, on open.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const pick = (project: Project) => {
        if (missing[project.id]) return;
        useProjects.getState().select(project.id);
        onDone();
    };

    const add = () => {
        onDone();
        void addProject();
    };

    const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
        const move = (next: number) => {
            event.preventDefault();
            keyboardRef.current = true;
            setActive(Math.max(0, Math.min(shown.length - 1, next)));
        };
        switch (event.key) {
            case "ArrowDown":
                return move(active + 1);
            case "ArrowUp":
                return move(active - 1);
            case "Enter": {
                event.preventDefault();
                const project = shown[active];
                if (project) pick(project);
                return;
            }
        }
    };

    return (
        <>
            <label className="-mx-1 -mt-1 mb-1 flex shrink-0 items-center gap-2 border-b border-border px-3.5">
                <MagnifyingGlassIcon className="size-3.5 shrink-0 text-muted/75" />
                <input
                    id={SEARCH_ID}
                    value={query}
                    onChange={(event) => {
                        setQuery(event.target.value);
                        keyboardRef.current = false;
                        setActive(0);
                        listRef.current?.scrollTo({ top: 0 });
                    }}
                    onKeyDown={onKeyDown}
                    placeholder="Search projects…"
                    aria-label="Search projects"
                    aria-activedescendant={shown[active] ? `project-row-${active}` : undefined}
                    spellCheck={false}
                    autoComplete="off"
                    className="h-8 w-full bg-transparent text-xs text-text outline-none placeholder:text-muted/75"
                />
            </label>

            <div
                ref={listRef}
                role="listbox"
                aria-label="Projects"
                style={{ maxHeight: VISIBLE_ROWS * ROW_PITCH }}
                className="flex flex-col gap-0.5 overflow-y-auto overscroll-contain [&::-webkit-scrollbar]:hidden"
            >
                {shown.length === 0 && (
                    <p className="px-2.5 py-3 text-center text-xs text-muted/75">No projects match.</p>
                )}
                {shown.map((project, index) => {
                    const gone = !!missing[project.id];
                    const isSelected = project.id === selected.id;
                    return (
                        <div
                            key={project.id}
                            id={`project-row-${index}`}
                            data-index={index}
                            role="option"
                            aria-selected={isSelected}
                            aria-disabled={gone || undefined}
                            onMouseMove={
                                index === active
                                    ? undefined
                                    : () => {
                                          keyboardRef.current = false;
                                          setActive(index);
                                      }
                            }
                            onClick={() => pick(project)}
                            className={cn(
                                "flex h-8 shrink-0 cursor-pointer items-center gap-2 rounded-md px-2 select-none",
                                "transition-colors duration-100",
                                isSelected ? "bg-hover" : index === active && "bg-raised",
                                gone && "cursor-default"
                            )}
                        >
                            <ProjectIcon id={project.id} className="size-3.5 text-muted" />
                            <span className={cn("flex min-w-0 flex-1 items-baseline gap-1.5", gone && "opacity-60")}>
                                <span className="max-w-full shrink-0 truncate text-xs text-text">{project.name}</span>
                                <span className={cn("min-w-0 truncate text-[11px]", gone ? "text-warning" : "text-muted/60")}>
                                    {gone ? "not found" : tildePath(project.path, home)}
                                </span>
                            </span>
                            {isSelected && <CheckIcon weight="bold" className="size-3 shrink-0 text-muted" />}
                        </div>
                    );
                })}
            </div>

            <div className="mt-1 border-t border-border pt-1">
                <button
                    type="button"
                    onClick={add}
                    className={cn(
                        "flex h-8 w-full cursor-pointer items-center gap-2 rounded-md px-2 text-left text-xs text-muted outline-none select-none",
                        "transition-colors duration-100 hover:bg-raised hover:text-text focus-visible:bg-raised focus-visible:text-text"
                    )}
                >
                    <FolderPlusIcon className="size-3.5 shrink-0" />
                    Add project…
                </button>
            </div>
        </>
    );
}
