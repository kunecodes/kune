import { ArrowDownIcon } from "@phosphor-icons/react";
import { useMemo, useRef } from "react";
import {
    answerPermission,
    answerQuestions,
    interruptThread
} from "@/features/threads/api";
import { AGENT_DEFAULT } from "@/features/harnesses/models";
import { AttachmentChip } from "@/features/threads/components/AttachmentChip";
import { Composer } from "@/features/threads/components/Composer";
import { ThreadShelf } from "@/features/threads/components/shelf/ThreadShelf";
import { AssistantTurn } from "@/features/threads/components/timeline/AssistantTurn";
import { ThreadContext } from "@/features/threads/context";
import { threadDraftKey } from "@/features/threads/drafts";
import { toastError } from "@/features/threads/errors";
import { useStickToBottom } from "@/features/threads/hooks/useStickToBottom";
import {
    chooseModel,
    choosePermissionMode,
    isRunning,
    sendToThread,
    useHistoryLoaded,
    useThreadEvents,
    useThreads
} from "@/features/threads/store";
import { toBlocks, toTurns } from "@/features/threads/timeline";
import { cn } from "@/lib/cn";
import { Skeleton, toast } from "@/ui";

function TimelineSkeleton() {
    return (
        <div aria-busy aria-label="Loading messages" className="flex flex-col gap-6">
            {[
                { prompt: "w-2/5", lines: 3 },
                { prompt: "w-1/3", lines: 4 },
                { prompt: "w-1/2", lines: 2 }
            ].map((turn, i) => (
                <div key={i} className="flex flex-col gap-6">
                    <Skeleton
                        className={cn("h-9 self-end rounded-2xl rounded-br-md", turn.prompt)}
                    />
                    <Skeleton.Text lines={turn.lines} />
                </div>
            ))}
        </div>
    );
}

function JumpToLatest({ visible, onJump }: { visible: boolean; onJump: () => void }) {
    return (
        <button
            type="button"
            onClick={onJump}
            tabIndex={visible ? 0 : -1}
            aria-hidden={!visible}
            className={cn(
                "absolute bottom-3 left-1/2 flex h-7 -translate-x-1/2 cursor-pointer items-center gap-1.5 rounded-full border border-border bg-raised pr-3 pl-2.5 text-sm text-text shadow-lg shadow-shadow/40 outline-none transition-[opacity,translate] duration-150 hover:bg-hover focus-visible:ring-1 focus-visible:ring-accent motion-reduce:transition-none",
                visible ? "opacity-100" : "pointer-events-none translate-y-2 opacity-0"
            )}
        >
            <ArrowDownIcon weight="bold" className="size-3" />
            Jump to latest
        </button>
    );
}

export function ThreadView({ threadId }: { threadId: string }) {
    const events = useThreadEvents(threadId);
    const loaded = useHistoryLoaded(threadId);
    const blocks = useMemo(() => toBlocks(events), [events]);
    const turns = useMemo(() => toTurns(blocks), [blocks]);
    const running = isRunning(events);
    const thread = useThreads((s) => s.threads.find((t) => t.id === threadId));
    const context = useMemo(
        () => ({ cwd: thread?.projectPath, harness: thread?.harness }),
        [thread?.projectPath, thread?.harness]
    );
    const scrollerRef = useRef<HTMLDivElement>(null);
    const contentRef = useRef<HTMLDivElement>(null);
    const { onScroll, pin, jumpToEnd, away } = useStickToBottom({
        id: threadId,
        scrollerRef,
        contentRef,
        content: events,
        live: running
    });

    const send = (prompt: string, attachments: string[]) => {
        if (running) {
            toast("Still working", {
                description: "Stop it or wait for it to finish."
            });
            return false;
        }
        pin();
        sendToThread(threadId, prompt, attachments).catch(toastError("Couldn't send"));
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div className="relative flex min-h-0 flex-1 flex-col">
                <div
                    ref={scrollerRef}
                    onScroll={onScroll}
                    className="min-h-0 flex-1 overflow-y-auto"
                >
                    <ThreadContext value={context}>
                        <div
                            ref={contentRef}
                            className="mx-auto flex w-full max-w-2xl flex-col gap-6 px-6 py-6"
                        >
                            {!loaded && (
                                <Skeleton.Delay>
                                    <TimelineSkeleton />
                                </Skeleton.Delay>
                            )}
                            {turns.map((turn, i) => (
                                <div key={turn.key} className="flex flex-col gap-6">
                                    {turn.prompt && (
                                        <div className="flex max-w-[80%] flex-col items-end gap-1.5 self-end">
                                            {turn.prompt.attachments.length > 0 && (
                                                <div className="flex flex-wrap items-end justify-end gap-1.5">
                                                    {turn.prompt.attachments.map((attachment) => (
                                                        <AttachmentChip
                                                            key={attachment.path}
                                                            path={attachment.path}
                                                            name={attachment.name}
                                                            image={attachment.mime !== null}
                                                        />
                                                    ))}
                                                </div>
                                            )}
                                            {turn.prompt.text && (
                                                <div className="rounded-2xl rounded-br-md bg-surface px-3.5 py-2 text-md whitespace-pre-wrap text-text">
                                                    {turn.prompt.text}
                                                </div>
                                            )}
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
                <JumpToLatest visible={away} onJump={jumpToEnd} />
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
                    draftKey={threadDraftKey(threadId)}
                    harness={thread?.harness ?? "claude"}
                    model={thread?.choice ?? AGENT_DEFAULT}
                    onModelChange={(choice) =>
                        chooseModel(threadId, choice).catch(
                            toastError("Couldn't change model")
                        )
                    }
                    permissionMode={thread?.permissionMode ?? "default"}
                    onPermissionModeChange={(mode) =>
                        choosePermissionMode(threadId, mode).catch(
                            toastError("Couldn't change permissions")
                        )
                    }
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
