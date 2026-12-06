import { create } from "zustand";
import { useProjects } from "@/features/projects/store";
import { showNewThread, showThread, useThreads } from "@/features/threads/store";

export type Location = { kind: "thread"; threadId: string } | { kind: "new"; projectId: string | null };

const LIMIT = 50;

// Only past and future locations are kept; the current one is read from the threads and projects stores,
// so changing them directly (starting a thread, picking a project) replaces it instead of adding a step.
interface NavigationState {
    back: Location[];
    forward: Location[];
}

export const useNavigation = create<NavigationState>(() => ({ back: [], forward: [] }));

export function openThread(threadId: string): void {
    navigate({ kind: "thread", threadId });
}

// Shows the new thread view, for `projectId` if given.
export function newThread(projectId?: string): void {
    navigate({ kind: "new", projectId: projectId ?? useProjects.getState().selectedId });
}

export function goBack(): void {
    step("back");
}

export function goForward(): void {
    step("forward");
}

export function listenMouseNavigation(): () => void {
    const onMouseUp = (event: MouseEvent) => {
        if (event.button !== 3 && event.button !== 4) return;
        event.preventDefault();
        if (event.button === 3) goBack();
        else goForward();
    };
    window.addEventListener("mouseup", onMouseUp);
    return () => window.removeEventListener("mouseup", onMouseUp);
}

function navigate(to: Location): void {
    const from = current();
    show(to);
    if (sameLocation(from, to)) return;
    useNavigation.setState((s) => ({ back: [...s.back, from].slice(-LIMIT), forward: [] }));
}

// Entries for threads that no longer exist are dropped on the way.
function step(direction: "back" | "forward"): void {
    const { back, forward } = useNavigation.getState();
    const [source, target] = direction === "back" ? [back, forward] : [forward, back];
    const here = current();
    const rest = [...source];
    let to: Location | undefined;
    while ((to = rest.pop()) && (!exists(to) || sameLocation(to, here)));
    if (to) show(to);
    const pushed = to ? [...target, here].slice(-LIMIT) : target;
    useNavigation.setState(direction === "back" ? { back: rest, forward: pushed } : { back: pushed, forward: rest });
}

function current(): Location {
    const { activeId } = useThreads.getState();
    return activeId
        ? { kind: "thread", threadId: activeId }
        : { kind: "new", projectId: useProjects.getState().selectedId };
}

function show(location: Location): void {
    if (location.kind === "thread") showThread(location.threadId);
    else showNewThread(location.projectId);
}

function exists(location: Location): boolean {
    return location.kind === "new" || useThreads.getState().threads.some((t) => t.id === location.threadId);
}

function sameLocation(a: Location, b: Location): boolean {
    return a.kind === "thread"
        ? b.kind === "thread" && a.threadId === b.threadId
        : b.kind === "new" && a.projectId === b.projectId;
}
