import { PermissionRecord } from "@/features/threads/components/PermissionRecord";
import { QuestionsRecord } from "@/features/threads/components/QuestionsRecord";
import type { Block } from "@/features/threads/timeline";

export function ThreadBlock({
    block,
    running
}: {
    block: Block;
    running: boolean;
}) {
    switch (block.kind) {
        case "prompt":
            return (
                <div className="max-w-[80%] self-end rounded-2xl bg-surface px-3.5 py-2 text-md whitespace-pre-wrap text-text">
                    {block.text}
                </div>
            );
        case "text":
            return (
                <p className="text-md leading-6 whitespace-pre-wrap text-text">
                    {block.text}
                </p>
            );
        case "reasoning":
            return (
                <details className="text-sm text-muted">
                    <summary className="cursor-pointer">Thinking</summary>
                    <p className="whitespace-pre-wrap">{block.text}</p>
                </details>
            );
        case "error":
            return (
                <p className="text-md whitespace-pre-wrap text-danger">
                    {block.text}
                </p>
            );
        case "status":
            return <p className="text-sm text-muted">{block.text}</p>;
        case "tool":
            return (
                <details className="text-sm text-muted">
                    <summary className="cursor-pointer">{block.name}</summary>
                    <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap">
                        {JSON.stringify(block.input, null, 2)}
                    </pre>
                    <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap">
                        {block.output ?? "…"}
                    </pre>
                </details>
            );
        case "permission":
            return <PermissionRecord block={block} running={running} />;
        case "questions":
            return <QuestionsRecord block={block} running={running} />;
    }
}
