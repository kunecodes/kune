import { CaretUpDownIcon, FolderPlusIcon } from "@phosphor-icons/react";
import { ProjectIcon } from "@/features/projects/components/ProjectIcon";
import { addProject, useProjects, useSelectedProject } from "@/features/projects/store";
import { cn } from "@/lib/cn";
import { Menu } from "@/ui";

const triggerClass = cn(
    "inline-flex h-7 max-w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs text-muted outline-none select-none",
    "transition-colors hover:bg-hover hover:text-text focus-visible:bg-hover focus-visible:text-text",
    "data-popup-open:bg-hover data-popup-open:text-text",
);

export function ProjectPicker() {
    const projects = useProjects((s) => s.projects);
    const missing = useProjects((s) => s.missing);
    const loaded = useProjects((s) => s.loaded);
    const selected = useSelectedProject();

    if (!loaded) return null;

    if (!selected) {
        return (
            <button type="button" className={triggerClass} onClick={() => void addProject()}>
                <FolderPlusIcon className="size-3.5 shrink-0" />
                Add a project to work in
            </button>
        );
    }

    return (
        <Menu>
            <Menu.Trigger className={triggerClass}>
                <ProjectIcon id={selected.id} className="size-3.5" />
                <span className="truncate">{selected.name}</span>
                <CaretUpDownIcon className="size-3 shrink-0" />
            </Menu.Trigger>
            <Menu.Content className="max-w-80">
                <Menu.RadioGroup value={selected.id} onValueChange={(id: string) => useProjects.getState().select(id)}>
                    {projects.map((project) => (
                        <Menu.RadioItem key={project.id} value={project.id} disabled={missing[project.id]}>
                            <span className="truncate">{project.name}</span>
                        </Menu.RadioItem>
                    ))}
                </Menu.RadioGroup>
                <Menu.Separator />
                <Menu.Item inset onClick={() => void addProject()}>
                    Add project…
                </Menu.Item>
            </Menu.Content>
        </Menu>
    );
}
