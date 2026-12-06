import type { BlockOf } from "@/features/threads/timeline";

export function PermissionRecord({
    block,
    running
}: {
    block: BlockOf<"permission">;
    running: boolean;
}) {
    const status =
        block.allowed === undefined
            ? running
                ? "waiting for approval"
                : "not answered"
            : block.allowed
              ? "allowed"
              : "denied";

    return (
        <p className="text-sm text-muted">
            {block.tool} {status}
        </p>
    );
}
