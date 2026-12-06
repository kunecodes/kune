import { cn } from "@/lib/cn";
import { fileIconUrl } from "@/lib/fileIcons";

export function FileIcon({ path, className }: { path: string; className?: string }) {
    return (
        <img
            src={fileIconUrl(path)}
            alt=""
            aria-hidden="true"
            draggable={false}
            className={cn("size-4 shrink-0 select-none", className)}
        />
    );
}
