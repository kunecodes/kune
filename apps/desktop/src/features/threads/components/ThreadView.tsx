import type { ThreadEvent, UserQuestion } from "@kunecodes/shared";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import {
    answerPermission,
    answerQuestions,
    interruptThread,
    sendPrompt
} from "@/features/threads/api";
import { Composer } from "@/features/threads/components/Composer";
import { isRunning, useThreadEvents } from "@/features/threads/store";
import { toast } from "@/ui";

type Block = {
    key: number;
    kind:
        | "prompt"
        | "text"
        | "reasoning"
        | "error"
        | "tool"
        | "permission"
        | "questions"
        | "status";
    text: string;
    id?: string;
    input?: unknown;
    output?: string;
    allowed?: boolean;
    questions?: UserQuestion[];
    answers?: string[] | null;
};

const PIN_SLACK = 40;

export function ThreadView({ threadId }: { threadId: string }) {
    const events = useThreadEvents(threadId);
    const blocks = useMemo(() => fold(events), [events]);
    const scrollerRef = useRef<HTMLDivElement>(null);
    const pinnedRef = useRef(true);
    const lastType = events.at(-1)?.event.type;
    const running = isRunning(events);

    useLayoutEffect(() => {
        const scroller = scrollerRef.current;
        if (scroller && pinnedRef.current)
            scroller.scrollTop = scroller.scrollHeight;
    }, [events]);

    const onScroll = () => {
        const scroller = scrollerRef.current;
        if (!scroller) return;
        pinnedRef.current =
            scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <
            PIN_SLACK;
    };

    const send = (prompt: string) => {
        if (running) {
            toast("Still working", {
                description: "Stop it or wait for it to finish."
            });
            return false;
        }
        pinnedRef.current = true;
        sendPrompt(threadId, prompt).catch((err) =>
            toast.error("Couldn't send", { description: String(err) })
        );
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div
                ref={scrollerRef}
                onScroll={onScroll}
                className="min-h-0 flex-1 overflow-y-auto"
            >
                <div className="mx-auto flex w-full max-w-2xl flex-col gap-3 px-6 py-6">
                    {blocks.map((block) => {
                        if (block.kind === "permission") {
                            return (
                                <PermissionRow
                                    key={block.key}
                                    block={block}
                                    threadId={threadId}
                                    running={running}
                                />
                            );
                        }
                        if (block.kind === "questions") {
                            return (
                                <QuestionsRow
                                    key={block.key}
                                    block={block}
                                    threadId={threadId}
                                    running={running}
                                />
                            );
                        }
                        return <BlockRow key={block.key} block={block} />;
                    })}
                    {running && (
                        <div className="flex items-center gap-3 text-sm text-muted">
                            {lastType !== "textDelta" && <span>Working…</span>}
                            <button
                                type="button"
                                onClick={() => void interruptThread(threadId)}
                                className="hover:text-text"
                            >
                                Stop
                            </button>
                        </div>
                    )}
                </div>
            </div>
            <div className="mx-auto w-full max-w-2xl px-6 pb-4">
                <Composer onSend={send} />
            </div>
        </div>
    );
}

function fold(events: ThreadEvent[]): Block[] {
    const blocks: Block[] = [];
    let streaming = null as Block | null;
    for (const { seq, event } of events) {
        if (event.type === "textDelta" || event.type === "reasoningDelta") {
            const kind = event.type === "textDelta" ? "text" : "reasoning";
            if (streaming?.kind === kind) streaming.text += event.text;
            else {
                streaming = { key: seq, kind, text: event.text };
                blocks.push(streaming);
            }
            continue;
        }
        streaming = null;
        if (event.type === "prompt" || event.type === "text")
            blocks.push({ key: seq, kind: event.type, text: event.text });
        if (event.type === "error")
            blocks.push({ key: seq, kind: "error", text: event.message });
        if (event.type === "toolCall") {
            blocks.push({
                key: seq,
                kind: "tool",
                text: event.name,
                id: event.id,
                input: event.input
            });
        }
        if (event.type === "toolResult") {
            const tool = blocks.find(
                (block) => block.kind === "tool" && block.id === event.id
            );
            if (tool) tool.output = event.output;
        }
        if (event.type === "permissionRequest") {
            blocks.push({
                key: seq,
                kind: "permission",
                text: event.tool,
                id: event.id,
                input: event.input
            });
        }
        if (event.type === "permissionResolved") {
            const request = blocks.find(
                (block) => block.kind === "permission" && block.id === event.id
            );
            if (request) request.allowed = event.allowed;
        }
        if (event.type === "questions") {
            blocks.push({
                key: seq,
                kind: "questions",
                text: "",
                id: event.id,
                questions: event.questions
            });
        }
        if (event.type === "questionsAnswered") {
            const asked = blocks.find(
                (block) => block.kind === "questions" && block.id === event.id
            );
            if (asked) asked.answers = event.answers;
        }
        if (event.type === "done" && event.status === "interrupted") {
            blocks.push({ key: seq, kind: "status", text: "Stopped" });
        }
    }
    return blocks;
}

function BlockRow({ block }: { block: Block }) {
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
        case "tool":
            return (
                <details className="text-sm text-muted">
                    <summary className="cursor-pointer">{block.text}</summary>
                    <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap">
                        {JSON.stringify(block.input, null, 2)}
                    </pre>
                    <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap">
                        {block.output ?? "…"}
                    </pre>
                </details>
            );
        case "permission":
        case "questions":
            return null;
        case "status":
            return <p className="text-sm text-muted">{block.text}</p>;
    }
}

function PermissionRow({
    block,
    threadId,
    running
}: {
    block: Block;
    threadId: string;
    running: boolean;
}) {
    const open = block.allowed === undefined && running;

    if (!open) {
        const status =
            block.allowed === undefined
                ? "not answered"
                : block.allowed
                  ? "allowed"
                  : "denied";
        return (
            <p className="text-sm text-muted">
                {block.text} {status}
            </p>
        );
    }

    const answer = (allow: boolean) => {
        if (!block.id) return;
        answerPermission(threadId, block.id, allow).catch((err) =>
            toast.error("Couldn't answer", { description: String(err) })
        );
    };

    return (
        <div className="flex flex-col gap-2 text-sm">
            <span className="text-text">Allow {block.text}?</span>
            <pre className="max-h-60 overflow-auto text-xs whitespace-pre-wrap text-muted">
                {JSON.stringify(block.input, null, 2)}
            </pre>
            <div className="flex gap-3">
                <button
                    type="button"
                    onClick={() => answer(true)}
                    className="text-text hover:underline"
                >
                    Allow
                </button>
                <button
                    type="button"
                    onClick={() => answer(false)}
                    className="text-muted hover:text-text"
                >
                    Deny
                </button>
            </div>
        </div>
    );
}

function QuestionsRow({
    block,
    threadId,
    running
}: {
    block: Block;
    threadId: string;
    running: boolean;
}) {
    const questions = block.questions ?? [];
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

    const answers = questions.map((_, i) =>
        [...picked[i], other[i].trim()].filter(Boolean).join(", ")
    );
    const complete = answers.every(Boolean);

    const submit = (value: string[] | null) => {
        if (!block.id) return;
        answerQuestions(threadId, block.id, value).catch((err) =>
            toast.error("Couldn't answer", { description: String(err) })
        );
    };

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
                        onChange={(event) =>
                            setOther((prev) =>
                                prev.map((v, j) =>
                                    j === i ? event.target.value : v
                                )
                            )
                        }
                        placeholder="Other…"
                        className="bg-transparent text-text outline-none placeholder:text-muted/75"
                    />
                </fieldset>
            ))}
            <div className="flex gap-3">
                <button
                    type="button"
                    disabled={!complete}
                    onClick={() => submit(answers)}
                    className="text-text hover:underline disabled:opacity-50"
                >
                    Answer
                </button>
                <button
                    type="button"
                    onClick={() => submit(null)}
                    className="text-muted hover:text-text"
                >
                    Dismiss
                </button>
            </div>
        </div>
    );
}
