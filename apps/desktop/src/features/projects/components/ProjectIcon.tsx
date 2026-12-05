import { FolderIcon } from "@phosphor-icons/react";
import { useProjects } from "@/features/projects/store";
import { cn } from "@/lib/cn";

export function ProjectIcon({ id, className }: { id: string; className?: string }) {
    const icon = useProjects((s) => s.icons[id]);
    const missing = useProjects((s) => s.missing[id] ?? false);

    if (missing) return <FolderIcon aria-label="Folder not found" className={cn("shrink-0 text-warning", className)} />;
    if (!icon) return <FolderIcon className={cn("shrink-0", className)} />;
    return <img src={icon} alt="" draggable={false} className={cn("shrink-0 rounded-xs object-contain", className)} />;
}
