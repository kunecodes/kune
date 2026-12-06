import type { BlockOf } from "@/features/threads/timeline";

export function QuestionsRecord({ block }: { block: BlockOf<"questions"> }) {
    const { answers } = block;

    return (
        <div className="flex flex-col gap-1 text-sm text-muted">
            {block.questions.map((question, i) => (
                <p key={i}>
                    {question.question}{" "}
                    <span className="text-text">
                        {answers === undefined
                            ? block.open
                                ? "waiting for an answer"
                                : "not answered"
                            : answers === null
                              ? "dismissed"
                              : answers[i]}
                    </span>
                </p>
            ))}
        </div>
    );
}
