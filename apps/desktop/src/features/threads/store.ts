import type { ModelChoice, PermissionMode, Thread, ThreadEvent } from "@kunecodes/shared";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { fitChoice, modelsOf, rememberChoice, sameChoice } from "@/features/harnesses/models";
import { rememberPermissionMode } from "@/features/harnesses/permissions";
import { useProjects } from "@/features/projects/store";
import {
    archiveThread,
    createThread,
    deleteThread,
    listThreads,
    onThreadEvent,
    pinThread,
    renameThread,
    sendPrompt,
    setThreadChoice,
    setThreadPermissionMode,
    threadHistory
} from "@/features/threads/api";

export type ThreadStatus = "idle" | "running" | "input" | "unread";

export type PendingRequest =
    | { kind: "permission"; id: string; tool: string }
    | { kind: "questions"; id: string };

// A turn that hasn't hit `done`: when it started and what it's waiting on the user for.
export interface LiveTurn {
    since: number;
    pending: PendingRequest[];
}

interface ThreadsState {
    threads: Thread[];
    loaded: boolean;
    activeId: string | null;
    events: Record<string, ThreadEvent[]>;
    live: Record<string, LiveTurn>;
    // Last seq seen per thread; device-local.
    seen: Record<string, number>;
}

export const useThreads = create<ThreadsState>()(
    persist(
        (): ThreadsState => ({
            threads: [],
            loaded: false,
            activeId: null,
            events: {},
            live: {},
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

// A thread's events are only ever a complete prefix, so having a list at all means its history is in.
export function useHistoryLoaded(threadId: string): boolean {
    return useThreads((s) => s.events[threadId] !== undefined);
}

export function isRunning(events: ThreadEvent[]): boolean {
    const last = events.at(-1);
    return last !== undefined && last.event.type !== "done";
}

export function useLiveTurn(threadId: string): LiveTurn | undefined {
    return useThreads((s) => s.live[threadId]);
}

// Most urgent first: waiting on the user, then working, then new since last opened.
export function useThreadStatus(threadId: string): ThreadStatus {
    return useThreads((s) => {
        const live = s.live[threadId];
        if (live) return live.pending.length > 0 ? "input" : "running";
        const stored =
            s.threads.find((thread) => thread.id === threadId)?.lastSeq ?? 0;
        const last = Math.max(s.events[threadId]?.at(-1)?.seq ?? 0, stored);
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
    } finally {
        useThreads.setState({ loaded: true });
    }
}

// Applies `change` right away and rolls it back if `save` fails.
async function patchThread(
    threadId: string,
    change: Partial<Thread>,
    save: () => Promise<void>
): Promise<void> {
    const thread = useThreads.getState().threads.find((t) => t.id === threadId);
    if (!thread) return;
    const previous = Object.fromEntries(
        Object.keys(change).map((key) => [key, thread[key as keyof Thread]])
    ) as Partial<Thread>;
    const apply = (values: Partial<Thread>) =>
        useThreads.setState((s) => ({
            threads: s.threads.map((t) => (t.id === threadId ? { ...t, ...values } : t))
        }));
    apply(change);
    try {
        await save();
    } catch (err) {
        apply(previous);
        throw err;
    }
}

export function setPinned(threadId: string, pinned: boolean): Promise<void> {
    return patchThread(threadId, { pinned }, () => pinThread(threadId, pinned));
}

export function setArchived(threadId: string, archived: boolean): Promise<void> {
    return patchThread(threadId, { archived }, () => archiveThread(threadId, archived));
}

export function setTitle(threadId: string, title: string): Promise<void> {
    const trimmed = title.trim();
    if (!trimmed) return Promise.resolve();
    return patchThread(threadId, { title: trimmed }, () => renameThread(threadId, trimmed));
}

export async function removeThread(threadId: string): Promise<void> {
    await deleteThread(threadId);
    useThreads.setState((s) => {
        const { [threadId]: _events, ...events } = s.events;
        const { [threadId]: _live, ...live } = s.live;
        const { [threadId]: _seen, ...seen } = s.seen;
        return {
            threads: s.threads.filter((thread) => thread.id !== threadId),
            events,
            live,
            seen
        };
    });
}

// Bypasses navigation history; UI should go through `@/features/navigation/store`.
export function showThread(threadId: string): void {
    useThreads.setState((s) => ({
        activeId: threadId,
        seen: { ...s.seen, [threadId]: s.events[threadId]?.at(-1)?.seq ?? 0 }
    }));
    void catchUp(threadId);
}

export function showNewThread(projectId: string | null): void {
    const { projects, select } = useProjects.getState();
    if (projectId && projects.some((project) => project.id === projectId)) select(projectId);
    useThreads.setState({ activeId: null });
}

// Applied to the thread right away; a live session switches on its next prompt.
export async function chooseModel(threadId: string, choice: ModelChoice): Promise<void> {
    const thread = useThreads.getState().threads.find((t) => t.id === threadId);
    if (!thread) return;
    const previous = thread.choice;
    const apply = (next: ModelChoice) =>
        useThreads.setState((s) => ({
            threads: s.threads.map((t) => (t.id === threadId ? { ...t, choice: next } : t))
        }));
    apply(choice);
    rememberChoice(thread.harness, choice);
    try {
        await setThreadChoice(threadId, choice);
    } catch (err) {
        apply(previous);
        throw err;
    }
}

// Applied to the thread right away; a live session switches too, even mid-turn.
export async function choosePermissionMode(threadId: string, mode: PermissionMode): Promise<void> {
    const thread = useThreads.getState().threads.find((t) => t.id === threadId);
    if (!thread) return;
    const previous = thread.permissionMode;
    const apply = (next: PermissionMode) =>
        useThreads.setState((s) => ({
            threads: s.threads.map((t) => (t.id === threadId ? { ...t, permissionMode: next } : t))
        }));
    apply(mode);
    rememberPermissionMode(mode);
    try {
        await setThreadPermissionMode(threadId, mode);
    } catch (err) {
        apply(previous);
        throw err;
    }
}

// Pins down what the picker shows (a default effort, say) before the agent runs on it.
export async function sendToThread(
    threadId: string,
    prompt: string,
    attachments: string[]
): Promise<void> {
    const thread = useThreads.getState().threads.find((t) => t.id === threadId);
    if (thread) {
        const fitted = fitChoice(modelsOf(thread.harness), thread.choice);
        if (!sameChoice(fitted, thread.choice)) await chooseModel(threadId, fitted);
    }
    await sendPrompt(threadId, prompt, attachments);
}

export async function startThread(
    projectPath: string,
    harness: string,
    choice: ModelChoice,
    permissionMode: PermissionMode,
    prompt: string,
    attachments: string[]
): Promise<void> {
    const thread = await createThread(
        projectPath,
        harness,
        fitChoice(modelsOf(harness), choice),
        permissionMode
    );
    useThreads.setState((s) => ({
        threads: [thread, ...s.threads],
        activeId: thread.id,
        events: { ...s.events, [thread.id]: s.events[thread.id] ?? [] }
    }));
    await sendPrompt(thread.id, prompt, attachments);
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
    } finally {
        useThreads.setState((s) =>
            s.events[threadId]
                ? s
                : { events: { ...s.events, [threadId]: [] } }
        );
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
        const stored = s.threads.find((thread) => thread.id === threadId);
        // The listed thread already reflects mode changes up to its lastSeq; only later ones apply.
        const moded = added.findLast(
            (event) =>
                event.event.type === "permissionMode" &&
                event.seq > (stored?.lastSeq ?? 0)
        )?.event;
        const threads =
            titled?.type === "title" || moded?.type === "permissionMode"
                ? s.threads.map((thread) =>
                      thread.id === threadId
                          ? {
                                ...thread,
                                ...(titled?.type === "title" && { title: titled.title }),
                                ...(moded?.type === "permissionMode" && {
                                    permissionMode: moded.mode
                                })
                            }
                          : thread
                  )
                : s.threads;
        const seen =
            s.activeId === threadId ? { ...s.seen, [threadId]: last } : s.seen;

        const live = { ...s.live };
        const turn = added.reduce(advance, live[threadId]);
        if (turn) live[threadId] = turn;
        else delete live[threadId];

        return {
            events: { ...s.events, [threadId]: [...list, ...added] },
            live,
            threads,
            seen
        };
    });
}

function advance(
    turn: LiveTurn | undefined,
    { at, event }: ThreadEvent
): LiveTurn | undefined {
    if (event.type === "done") return undefined;
    const current: LiveTurn = event.type === "prompt" || !turn ? { since: at, pending: [] } : turn;
    switch (event.type) {
        case "permissionRequest":
            return {
                ...current,
                pending: [...current.pending, { kind: "permission", id: event.id, tool: event.tool }]
            };
        case "questions":
            return {
                ...current,
                pending: [...current.pending, { kind: "questions", id: event.id }]
            };
        case "permissionResolved":
            return {
                ...current,
                pending: current.pending.filter((r) => r.kind !== "permission" || r.id !== event.id)
            };
        case "questionsAnswered":
            return {
                ...current,
                pending: current.pending.filter((r) => r.kind !== "questions" || r.id !== event.id)
            };
        default:
            return current;
    }
}
