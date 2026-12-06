import type { Thread, ThreadEvent } from "@kunecodes/shared";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { useProjects } from "@/features/projects/store";
import {
    createThread,
    listThreads,
    onThreadEvent,
    sendPrompt,
    threadHistory
} from "@/features/threads/api";

export type ThreadStatus = "idle" | "running" | "unread";

interface ThreadsState {
    threads: Thread[];
    activeId: string | null;
    events: Record<string, ThreadEvent[]>;
    // Last seq seen per thread; device-local.
    seen: Record<string, number>;
}

export const useThreads = create<ThreadsState>()(
    persist(
        (): ThreadsState => ({
            threads: [],
            activeId: null,
            events: {},
            seen: {}
        }),
        {
            name: "kune.threads.ui",
            partialize: ({ seen }) => ({ seen })
        }
    )
);

const NO_EVENTS: ThreadEvent[] = [];

export function useThreadEvents(threadId: string): ThreadEvent[] {
    return useThreads((s) => s.events[threadId] ?? NO_EVENTS);
}

export function isRunning(events: ThreadEvent[]): boolean {
    const last = events.at(-1);
    return last !== undefined && last.event.type !== "done";
}

export function useThreadStatus(threadId: string): ThreadStatus {
    return useThreads((s) => {
        const events = s.events[threadId] ?? NO_EVENTS;
        if (isRunning(events)) return "running";
        const stored =
            s.threads.find((thread) => thread.id === threadId)?.lastSeq ?? 0;
        const last = Math.max(events.at(-1)?.seq ?? 0, stored);
        return s.activeId !== threadId && last > (s.seen[threadId] ?? 0)
            ? "unread"
            : "idle";
    });
}

export function useThreadLastAt(thread: Thread): number {
    const live = useThreads((s) => s.events[thread.id]?.at(-1)?.at ?? 0);
    return Math.max(thread.lastAt, live);
}

export async function loadThreads(): Promise<void> {
    try {
        const threads = await listThreads();
        useThreads.setState((s) => {
            // Threads this device has never tracked start as seen, so old ones don't all light up.
            const seen = { ...s.seen };
            for (const thread of threads) seen[thread.id] ??= thread.lastSeq;
            return { threads, seen };
        });
    } catch (err) {
        console.error("threads: load failed", err);
    }
}

export function openThread(threadId: string): void {
    useThreads.setState((s) => ({
        activeId: threadId,
        seen: { ...s.seen, [threadId]: s.events[threadId]?.at(-1)?.seq ?? 0 }
    }));
    void catchUp(threadId);
}

// Shows the new thread view, for `projectId` if given.
export function newThread(projectId?: string): void {
    if (projectId) useProjects.getState().select(projectId);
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
        const seen =
            s.activeId === threadId ? { ...s.seen, [threadId]: last } : s.seen;

        return {
            events: { ...s.events, [threadId]: [...list, ...added] },
            threads,
            seen
        };
    });
}
