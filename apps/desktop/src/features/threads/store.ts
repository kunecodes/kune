import type { Thread, ThreadEvent } from "@kunecodes/shared";
import { create } from "zustand";
import {
    createThread,
    listThreads,
    onThreadEvent,
    sendPrompt,
    threadHistory
} from "@/features/threads/api";

interface ThreadsState {
    threads: Thread[];
    activeId: string | null;
    events: Record<string, ThreadEvent[]>;
}

export const useThreads = create<ThreadsState>()(() => ({
    threads: [],
    activeId: null,
    events: {}
}));

const NO_EVENTS: ThreadEvent[] = [];

export function useThreadEvents(threadId: string): ThreadEvent[] {
    return useThreads((s) => s.events[threadId] ?? NO_EVENTS);
}

export async function loadThreads(): Promise<void> {
    try {
        useThreads.setState({ threads: await listThreads() });
    } catch (err) {
        console.error("threads: load failed", err);
    }
}

export function openThread(threadId: string): void {
    useThreads.setState({ activeId: threadId });
    void catchUp(threadId);
}

export function newThread(): void {
    useThreads.setState({ activeId: null });
}

export async function startThread(
    projectPath: string,
    prompt: string
): Promise<void> {
    const thread = await createThread(projectPath);
    useThreads.setState((s) => ({
        threads: [thread, ...s.threads],
        activeId: thread.id
    }));
    await sendPrompt(thread.id, prompt);
}

export function listenThreadEvents(): () => void {
    let stop: (() => void) | undefined;
    let cancelled = false;
    void onThreadEvent(receive).then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
    });
    return () => {
        cancelled = true;
        stop?.();
    };
}

function lastSeq(threadId: string): number {
    return useThreads.getState().events[threadId]?.at(-1)?.seq ?? 0;
}

function receive(event: ThreadEvent): void {
    if (event.seq > lastSeq(event.threadId) + 1) void catchUp(event.threadId);
    else ingest(event.threadId, [event]);
}

async function catchUp(threadId: string): Promise<void> {
    try {
        ingest(threadId, await threadHistory(threadId, lastSeq(threadId)));
    } catch (err) {
        console.error("threads: history failed", err);
    }
}

// Appends only the next seq in line, so duplicates and out-of-order arrivals are dropped.
function ingest(threadId: string, incoming: ThreadEvent[]): void {
    useThreads.setState((s) => {
        const list = s.events[threadId] ?? [];
        let last = list.at(-1)?.seq ?? 0;
        const added: ThreadEvent[] = [];
        for (const event of [...incoming].sort((a, b) => a.seq - b.seq)) {
            if (event.seq !== last + 1) continue;
            added.push(event);
            last = event.seq;
        }
        if (added.length === 0) return s;

        const titled = added.findLast(
            (event) => event.event.type === "title"
        )?.event;
        const threads =
            titled?.type === "title"
                ? s.threads.map((thread) =>
                      thread.id === threadId
                          ? { ...thread, title: titled.title }
                          : thread
                  )
                : s.threads;

        return {
            events: { ...s.events, [threadId]: [...list, ...added] },
            threads
        };
    });
}
