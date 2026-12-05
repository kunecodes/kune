import type { ThreadEvent } from "@kunecodes/shared";
import { useEffect, useRef } from "react";
import { sendPrompt } from "@/features/threads/api";
import { Composer } from "@/features/threads/components/Composer";
import { useThreadEvents } from "@/features/threads/store";
import { toast } from "@/ui";

export function ThreadView({ threadId }: { threadId: string }) {
    const events = useThreadEvents(threadId);
    const endRef = useRef<HTMLDivElement>(null);
    const lastType = events.at(-1)?.event.type;
    const running =
        lastType !== undefined && lastType !== "done" && lastType !== "error";

    useEffect(() => {
        endRef.current?.scrollIntoView({ block: "end" });
    }, [events.length]);

    const send = (prompt: string) => {
        sendPrompt(threadId, prompt).catch((err) =>
            toast.error("Couldn't send", { description: String(err) })
        );
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1 overflow-y-auto">
                <div className="mx-auto flex w-full max-w-2xl flex-col gap-4 px-6 py-6">
                    {events.map((event) => (
                        <EventRow key={event.seq} event={event} />
                    ))}
                    {running && <p className="text-sm text-muted">Working…</p>}
                    <div ref={endRef} />
                </div>
            </div>
            <div className="mx-auto w-full max-w-2xl px-6 pb-4">
                <Composer onSend={send} />
            </div>
        </div>
    );
}

function EventRow({ event }: { event: ThreadEvent }) {
    const e = event.event;
    switch (e.type) {
        case "prompt":
            return (
                <div className="max-w-[80%] self-end rounded-2xl bg-surface px-3.5 py-2 text-md whitespace-pre-wrap text-text">
                    {e.text}
                </div>
            );
        case "text":
            return (
                <p className="text-md leading-6 whitespace-pre-wrap text-text">
                    {e.text}
                </p>
            );
        case "error":
            return <p className="text-md text-danger">{e.message}</p>;
        case "done":
            return null;
    }
}
