import type { ReactNode } from "react";
import { type LineIcon, lineClassName, targetClassName } from "@/features/threads/components/timeline/Line";
import { cn } from "@/lib/cn";

// A line like a tool call's for something the agent asked: what happened, and what it was about.
// It shimmers while it waits on the user.
export function RecordLine({
    icon: Icon,
    verb,
    pending = false,
    children
}: {
    icon: LineIcon;
    verb: string;
    pending?: boolean;
    children?: ReactNode;
}) {
    return (
        <div className={lineClassName}>
            <Icon className="size-3.5 shrink-0 text-muted/70" />
            <span className={cn("shrink-0 text-muted", pending && "shimmer")}>{verb}</span>
            {children && <span className={targetClassName}>{children}</span>}
        </div>
    );
}
