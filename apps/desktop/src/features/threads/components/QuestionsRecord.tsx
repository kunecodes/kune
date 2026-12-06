import { ChatCircleDotsIcon } from "@phosphor-icons/react";
import { RecordLine } from "@/features/threads/components/RecordLine";
import type { BlockOf } from "@/features/threads/timeline";
import { Tooltip } from "@/ui";

// What the agent asked mid-turn and what came back. While it waits it's answered on the shelf.
export function QuestionsRecord({ block }: { block: BlockOf<"questions"> }) {
    const { questions, answers, open } = block;
    const several = questions.length > 1;
    const first = questions[0];
    const count = `${questions.length} questions`;

    if (!answers) {
        const verb = open ? "Asking" : answers === null ? "Dismissed" : "Not answered";
        return (
            <RecordLine icon={ChatCircleDotsIcon} verb={verb} pending={open}>
                {several ? count : first?.question}
            </RecordLine>
        );
    }
    return (
        <div className="flex flex-col">
            <RecordLine icon={ChatCircleDotsIcon} verb={several ? `Asked ${count}` : "Asked"}>
                {!several && first?.question}
            </RecordLine>
            <dl className="pl-[22px]">
                {questions.map((question, i) => (
                    <div key={i} className="flex min-h-[26px] min-w-0 gap-2 py-[3px] text-base leading-5">
                        {several ? (
                            <Tooltip content={question.question} side="top">
                                <dt className="shrink-0 text-muted">{question.header}</dt>
                            </Tooltip>
                        ) : (
                            <dt className="sr-only">{question.header}</dt>
                        )}
                        <dd className="min-w-0 wrap-anywhere whitespace-pre-wrap text-text/90">
                            {answers[i] || "—"}
                        </dd>
                    </div>
                ))}
            </dl>
        </div>
    );
}
