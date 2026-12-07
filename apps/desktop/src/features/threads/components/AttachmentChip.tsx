import { XIcon } from "@phosphor-icons/react";
import { baseName, useAttachmentPreview } from "@/features/threads/attachments";
import { cn } from "@/lib/cn";
import { FileIcon, Tooltip } from "@/ui";

export interface AttachmentChipProps {
    path: string;
    name?: string;
    // Whether it may be an image; `false` skips looking for a preview.
    image?: boolean;
    onRemove?: () => void;
    className?: string;
}

export function AttachmentChip({ path, name = baseName(path), image, onRemove, className }: AttachmentChipProps) {
    const preview = useAttachmentPreview(path, image);

    return (
        <div className={cn("group/chip relative", className)}>
            <Tooltip content={<span className="break-all">{path}</span>}>
                {preview ? (
                    <img
                        src={preview}
                        alt={name}
                        draggable={false}
                        className="size-14 rounded-lg border border-border bg-raised object-cover"
                    />
                ) : (
                    <div className="flex h-8 max-w-56 items-center gap-1.5 rounded-lg border border-border bg-raised pr-2.5 pl-2 text-sm text-text">
                        <FileIcon path={name} />
                        <span className="truncate">{name}</span>
                    </div>
                )}
            </Tooltip>
            {onRemove && (
                <button
                    type="button"
                    aria-label={`Remove ${name}`}
                    onClick={onRemove}
                    className={cn(
                        "absolute -top-1.5 -right-1.5 inline-flex size-4.5 items-center justify-center rounded-full border border-border bg-raised text-muted outline-none",
                        "opacity-0 transition-opacity duration-150 group-hover/chip:opacity-100 hover:text-text focus-visible:opacity-100"
                    )}
                >
                    <XIcon className="size-2.5" weight="bold" />
                </button>
            )}
        </div>
    );
}
