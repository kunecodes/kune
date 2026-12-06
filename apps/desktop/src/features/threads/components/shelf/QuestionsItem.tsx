import { useState } from "react";
import type { UserQuestion } from "@kunecodes/shared";
import {
    ChatCircleDotsIcon,
    CheckCircleIcon,
    CheckIcon,
    CheckSquareIcon,
    CircleIcon,
    PencilSimpleIcon,
    SquareIcon
} from "@phosphor-icons/react";
import type { Openness } from "@/features/shelf/Shelf";
import {
    ShelfItem,
    ShelfTitle,
    shelfActionsClassName,
    shelfTabClassName
} from "@/features/shelf/ShelfItem";
import { cn } from "@/lib/cn";
import { Button } from "@/ui";

type Draft = { picked: string[]; custom: string };

const EMPTY: Draft = { picked: [], custom: "" };

function labelsOf(draft: Draft = EMPTY): string[] {
    const custom = draft.custom.trim();
    return custom ? [...draft.picked, custom] : draft.picked;
}

const optionClassName =
    "flex w-full shrink-0 cursor-pointer gap-2 rounded-lg px-2.5 text-left outline-none transition-colors";

// A tab per question when there are several. Picking a single-choice option moves
// on to the next tab; the last waits for Submit so the answers can be looked over.
export function QuestionsItem({
    questions,
    openness,
    onAnswer
}: {
    questions: UserQuestion[];
    openness: Openness;
    onAnswer: (answers: string[]) => void;
}) {
    const [step, setStep] = useState(0);
    const [drafts, setDrafts] = useState<Draft[]>(() =>
        questions.map(() => EMPTY)
    );
    const question = questions[step];
    if (!question) return null;

    const draft = drafts[step] ?? EMPTY;
    const several = questions.length > 1;
    const last = step === questions.length - 1;
    const custom = draft.custom.trim().length > 0;

    const edit = (change: (draft: Draft) => Draft) =>
        setDrafts((all) => all.map((d, i) => (i === step ? change(d) : d)));

    const next = () => {
        if (!labelsOf(draft).length) return;
        if (!last) return setStep(step + 1);
        const missing = drafts.findIndex((d) => !labelsOf(d).length);
        if (missing !== -1) return setStep(missing);
        onAnswer(drafts.map((d) => labelsOf(d).join(", ")));
    };

    const pick = (label: string) => {
        if (question.multiSelect) {
            edit((d) => ({
                ...d,
                picked: d.picked.includes(label)
                    ? d.picked.filter((p) => p !== label)
                    : [...d.picked, label]
            }));
            return;
        }
        edit(() => ({ picked: [label], custom: "" }));
        if (!last) setStep(step + 1);
    };

    const [Off, On] = question.multiSelect
        ? [SquareIcon, CheckSquareIcon]
        : [CircleIcon, CheckCircleIcon];
    const asked = (
        <>
            {question.question}
            {question.multiSelect && (
                <span className="ml-2 text-sm whitespace-nowrap text-muted">
                    Pick any
                </span>
            )}
        </>
    );
    const unanswered =
        questions[drafts.findIndex((d) => !labelsOf(d).length)] ?? question;

    return (
        <ShelfItem
            icon={ChatCircleDotsIcon}
            label={several ? `${questions.length} questions` : question.header}
            summary={unanswered.question}
            action="Answer"
            openness={openness}
            title={
                several ? (
                    <div
                        role="tablist"
                        aria-label="Questions"
                        className="-ml-1 flex h-8 min-w-0 flex-1 items-center gap-1 overflow-x-auto [&::-webkit-scrollbar]:hidden"
                    >
                        {questions.map((q, i) => (
                            <button
                                key={i}
                                type="button"
                                role="tab"
                                aria-selected={i === step}
                                onClick={() => setStep(i)}
                                className={cn(
                                    shelfTabClassName,
                                    i === step
                                        ? "bg-raised text-text"
                                        : "text-muted"
                                )}
                            >
                                {labelsOf(drafts[i]).length > 0 ? (
                                    <CheckIcon className="size-3" weight="bold" />
                                ) : (
                                    <span className="tabular opacity-70">
                                        {i + 1}
                                    </span>
                                )}
                                {q.header}
                            </button>
                        ))}
                    </div>
                ) : (
                    <ShelfTitle>{asked}</ShelfTitle>
                )
            }
        >
            <div role={several ? "tabpanel" : undefined}>
                {several && (
                    <p className="pt-1 pr-2.5 pb-0.5 pl-8.5 leading-5 wrap-anywhere whitespace-pre-wrap text-text">
                        {asked}
                    </p>
                )}
                <div
                    role="group"
                    aria-label={question.question}
                    className="flex max-h-[45vh] flex-col gap-0.5 overflow-y-auto pt-2"
                >
                    {question.options.map((option) => {
                        const selected = draft.picked.includes(option.label);
                        return (
                            <button
                                key={option.label}
                                type="button"
                                aria-pressed={selected}
                                onClick={() => pick(option.label)}
                                className={cn(
                                    optionClassName,
                                    "items-start py-2",
                                    selected
                                        ? "bg-hover"
                                        : "hover:bg-hover/60 focus-visible:bg-hover/60"
                                )}
                            >
                                <span
                                    className={cn(
                                        "grid h-5 w-4 shrink-0 place-items-center text-muted",
                                        selected && "text-text"
                                    )}
                                >
                                    {selected ? (
                                        <On className="size-4" weight="fill" />
                                    ) : (
                                        <Off className="size-4" />
                                    )}
                                </span>
                                <span className="flex min-w-0 flex-1 flex-col gap-0.5 leading-5 wrap-anywhere">
                                    <span className="text-text">
                                        {option.label}
                                    </span>
                                    {option.description &&
                                        option.description !== option.label && (
                                            <span className="text-sm text-muted">
                                                {option.description}
                                            </span>
                                        )}
                                </span>
                            </button>
                        );
                    })}
                    <label
                        className={cn(
                            optionClassName,
                            "cursor-text items-center focus-within:bg-hover/60 hover:bg-hover/60",
                            custom && "bg-hover/60"
                        )}
                    >
                        <span
                            className={cn(
                                "grid w-4 shrink-0 place-items-center text-muted",
                                custom && "text-text"
                            )}
                        >
                            <PencilSimpleIcon className="size-3.5" />
                        </span>
                        <input
                            value={draft.custom}
                            onChange={(event) => {
                                const text = event.target.value;
                                edit((d) => ({
                                    picked: question.multiSelect ? d.picked : [],
                                    custom: text
                                }));
                            }}
                            onKeyDown={(event) => {
                                if (
                                    event.key !== "Enter" ||
                                    event.nativeEvent.isComposing
                                )
                                    return;
                                event.preventDefault();
                                next();
                            }}
                            aria-label="Something else"
                            placeholder="Something else…"
                            className="h-9 min-w-0 flex-1 bg-transparent text-text outline-none placeholder:text-muted"
                        />
                    </label>
                </div>
                <div className={shelfActionsClassName}>
                    {step > 0 && (
                        <Button
                            variant="ghost"
                            size="xs"
                            className="text-sm"
                            onClick={() => setStep(step - 1)}
                        >
                            Back
                        </Button>
                    )}
                    <Button
                        size="xs"
                        className="text-sm"
                        disabled={!labelsOf(draft).length}
                        onClick={next}
                    >
                        {last ? "Submit" : "Next"}
                    </Button>
                </div>
            </div>
        </ShelfItem>
    );
}
