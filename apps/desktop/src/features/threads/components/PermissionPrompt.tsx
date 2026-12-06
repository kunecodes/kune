import { answerPermission } from "@/features/threads/api";
import { toastError } from "@/features/threads/errors";
import type { BlockOf } from "@/features/threads/timeline";

export function PermissionPrompt({
    block,
    threadId,
    running
}: {
    block: BlockOf<"permission">;
    threadId: string;
    running: boolean;
}) {
    if (block.allowed !== undefined || !running) {
        const status =
            block.allowed === undefined
                ? "not answered"
                : block.allowed
                  ? "allowed"
                  : "denied";
        return (
            <p className="text-sm text-muted">
                {block.tool} {status}
            </p>
        );
    }

    const answer = (allow: boolean) =>
        answerPermission(threadId, block.id, allow).catch(
            toastError("Couldn't answer")
        );

    return (
        <div className="flex flex-col gap-2 text-sm">
            <span className="text-text">Allow {block.tool}?</span>
            <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap text-muted">
                {JSON.stringify(block.input, null, 2)}
            </pre>
            <div className="flex gap-3">
                <button
                    type="button"
                    onClick={() => void answer(true)}
                    className="text-text hover:underline"
                >
                    Allow
                </button>
                <button
                    type="button"
                    onClick={() => void answer(false)}
                    className="text-muted hover:text-text"
                >
                    Deny
                </button>
            </div>
        </div>
    );
}
