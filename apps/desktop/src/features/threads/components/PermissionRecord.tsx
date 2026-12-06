import { use } from "react";
import { RecordLine } from "@/features/threads/components/RecordLine";
import { ICONS } from "@/features/threads/components/timeline/ToolLines";
import { ThreadContext } from "@/features/threads/context";
import type { BlockOf } from "@/features/threads/timeline";
import { baseName, kindOf, lineContent } from "@/features/threads/tools";

// An approval asked for a call no line shows, and how it went.
export function PermissionRecord({ block }: { block: BlockOf<"permission"> }) {
    const { cwd } = use(ThreadContext);
    const call = { kind: "tool" as const, key: block.key, at: block.at, id: block.id, name: block.tool, input: block.input };
    const { label, file, detail } = lineContent(call, "pending", cwd);
    const target = detail || (file && baseName(file));
    const verb = block.open
        ? "Needs approval"
        : block.allowed === undefined
          ? "Not answered"
          : block.allowed
            ? "Allowed"
            : "Denied";

    return (
        <RecordLine icon={ICONS[kindOf(block.tool)]} verb={verb} pending={block.open}>
            {target ? `${label} ${target}` : label}
        </RecordLine>
    );
}
