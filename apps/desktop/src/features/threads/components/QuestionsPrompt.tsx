import { useState } from "react";
import { answerQuestions } from "@/features/threads/api";
import { toastError } from "@/features/threads/errors";
import type { BlockOf } from "@/features/threads/timeline";

export function QuestionsPrompt({
    block,
    threadId,
    running
}: {
    block: BlockOf<"questions">;
    threadId: string;
    running: boolean;
}) {
    const { questions } = block;
    const [picked, setPicked] = useState<string[][]>(() =>
        questions.map(() => [])
    );
    const [other, setOther] = useState<string[]>(() => questions.map(() => ""));

    if (block.answers !== undefined || !running) {
        return (
            <div className="flex flex-col gap-1 text-sm text-muted">
                {questions.map((question, i) => (
                    <p key={i}>
                        {question.question}{" "}
                        <span className="text-text">
                            {block.answers === undefined
                                ? "not answered"
                                : block.answers === null
                                  ? "dismissed"
                                  : block.answers[i]}
                        </span>
                    </p>
                ))}
            </div>
        );
    }

    const pick = (i: number, label: string, multi: boolean) =>
        setPicked((prev) =>
            prev.map((labels, j) => {
                if (j !== i) return labels;
                if (!multi) return [label];
                return labels.includes(label)
                    ? labels.filter((l) => l !== label)
                    : [...labels, label];
            })
        );

    const setOtherAt = (i: number, value: string) =>
        setOther((prev) => prev.map((v, j) => (j === i ? value : v)));

    const answers = questions.map((_, i) =>
        [...picked[i], other[i].trim()].filter(Boolean).join(", ")
    );
    const complete = answers.every(Boolean);

    const submit = (value: string[] | null) =>
        answerQuestions(threadId, block.id, value).catch(
            toastError("Couldn't answer")
        );

    return (
        <div className="flex flex-col gap-3 text-sm">
            {questions.map((question, i) => (
                <fieldset key={i} className="flex flex-col gap-1">
                    <legend className="mb-1 text-text">
                        {question.question}
                    </legend>
                    {question.options.map((option) => (
                        <label
                            key={option.label}
                            className="flex items-start gap-2 text-muted"
                        >
                            <input
                                type={
                                    question.multiSelect ? "checkbox" : "radio"
                                }
                                name={`${block.id}-${i}`}
                                checked={picked[i].includes(option.label)}
                                onChange={() =>
                                    pick(i, option.label, question.multiSelect)
                                }
                            />
                            <span>
                                <span className="text-text">
                                    {option.label}
                                </span>
                                {option.description &&
                                    ` — ${option.description}`}
                            </span>
                        </label>
                    ))}
                    <input
                        value={other[i]}
                        onChange={(event) => setOtherAt(i, event.target.value)}
                        placeholder="Other…"
                        className="bg-transparent text-text outline-none placeholder:text-muted/75"
                    />
                </fieldset>
            ))}
            <div className="flex gap-3">
                <button
                    type="button"
                    disabled={!complete}
                    onClick={() => void submit(answers)}
                    className="text-text hover:underline disabled:opacity-50"
                >
                    Answer
                </button>
                <button
                    type="button"
                    onClick={() => void submit(null)}
                    className="text-muted hover:text-text"
                >
                    Dismiss
                </button>
            </div>
        </div>
    );
}
