import { useMemo, useRef } from "react";
import {
    answerPermission,
    answerQuestions,
    interruptThread,
    sendPrompt
} from "@/features/threads/api";
import { Composer } from "@/features/threads/components/Composer";
import { ThreadShelf } from "@/features/threads/components/shelf/ThreadShelf";
import { ThreadBlock } from "@/features/threads/components/ThreadBlock";
import { toastError } from "@/features/threads/errors";
import { useStickToBottom } from "@/features/threads/hooks/useStickToBottom";
import { isRunning, useThreadEvents } from "@/features/threads/store";
import { toBlocks } from "@/features/threads/timeline";
import { toast } from "@/ui";

export function ThreadView({ threadId }: { threadId: string }) {
    const events = useThreadEvents(threadId);
    const blocks = useMemo(() => toBlocks(events), [events]);
    const running = isRunning(events);
    const streaming = events.at(-1)?.event.type === "textDelta";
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
                <div className="mx-auto flex w-full max-w-2xl flex-col gap-3 px-6 py-6">
                    {blocks.map((block) => (
                        <ThreadBlock
                            key={block.key}
                            block={block}
                            running={running}
                        />
                    ))}
                    {running && (
                        <div className="flex items-center gap-3 text-sm text-muted">
                            {!streaming && <span>Working…</span>}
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
                <Composer onSend={send} />
            </div>
        </div>
    );
}
