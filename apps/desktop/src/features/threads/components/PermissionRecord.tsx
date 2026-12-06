import type { BlockOf } from "@/features/threads/timeline";

export function PermissionRecord({ block }: { block: BlockOf<"permission"> }) {
    const status =
        block.allowed === undefined
            ? block.open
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
