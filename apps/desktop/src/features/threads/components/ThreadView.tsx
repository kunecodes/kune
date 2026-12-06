import { useMemo, useRef } from "react";
import {
    answerPermission,
    answerQuestions,
    interruptThread,
    sendPrompt
} from "@/features/threads/api";
import { Composer } from "@/features/threads/components/Composer";
import { ThreadShelf } from "@/features/threads/components/shelf/ThreadShelf";
import { AssistantTurn } from "@/features/threads/components/timeline/AssistantTurn";
import { ThreadContext } from "@/features/threads/context";
import { toastError } from "@/features/threads/errors";
import { useStickToBottom } from "@/features/threads/hooks/useStickToBottom";
import { isRunning, useThreadEvents, useThreads } from "@/features/threads/store";
import { toBlocks, toTurns } from "@/features/threads/timeline";
import { toast } from "@/ui";

export function ThreadView({ threadId }: { threadId: string }) {
    const events = useThreadEvents(threadId);
    const blocks = useMemo(() => toBlocks(events), [events]);
    const turns = useMemo(() => toTurns(blocks), [blocks]);
    const running = isRunning(events);
    const thread = useThreads((s) => s.threads.find((t) => t.id === threadId));
    const context = useMemo(
        () => ({ cwd: thread?.projectPath, harness: thread?.harness }),
        [thread?.projectPath, thread?.harness]
    );
    const scrollerRef = useRef<HTMLDivElement>(null);
    const { onScroll, pin } = useStickToBottom(scrollerRef, events);

    const send = (prompt: string) => {
        if (running) {
            toast("Still working", {
                description: "Stop it or wait for it to finish."
            });
            return false;
        }
        pin();
        sendPrompt(threadId, prompt).catch(toastError("Couldn't send"));
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div
                ref={scrollerRef}
                onScroll={onScroll}
                className="min-h-0 flex-1 overflow-y-auto"
            >
                <ThreadContext value={context}>
                    <div className="mx-auto flex w-full max-w-2xl flex-col gap-6 px-6 py-6">
                        {turns.map((turn, i) => (
                            <div key={turn.key} className="flex flex-col gap-6">
                                {turn.prompt && (
                                    <div className="max-w-[80%] self-end rounded-2xl rounded-br-md bg-surface px-3.5 py-2 text-md whitespace-pre-wrap text-text">
                                        {turn.prompt.text}
                                    </div>
                                )}
                                <AssistantTurn
                                    turn={turn}
                                    live={running && i === turns.length - 1}
                                />
                            </div>
                        ))}
                    </div>
                </ThreadContext>
            </div>
            <div className="mx-auto w-full max-w-2xl px-6 pb-4">
                <ThreadShelf
                    blocks={blocks}
                    running={running}
                    onPermission={(requestId, allow) =>
                        answerPermission(threadId, requestId, allow).catch(
                            toastError("Couldn't answer")
                        )
                    }
                    onQuestions={(requestId, answers) =>
                        answerQuestions(threadId, requestId, answers).catch(
                            toastError("Couldn't answer")
                        )
                    }
                />
                <Composer
                    running={running}
                    onSend={send}
                    onStop={() =>
                        interruptThread(threadId).catch(
                            toastError("Couldn't stop")
                        )
                    }
                />
            </div>
        </div>
    );
}
