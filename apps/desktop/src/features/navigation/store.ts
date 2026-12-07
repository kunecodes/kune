import { create } from "zustand";
import { persist } from "zustand/middleware";
import { useProjects } from "@/features/projects/store";
import { clearDraft, newThreadDraftKey } from "@/features/threads/drafts";
import { showNewThread, showThread, useThreads } from "@/features/threads/store";

export type Location = { kind: "thread"; threadId: string } | { kind: "new"; projectId: string | null };

export interface Tab {
    id: string;
    location: Location;
    back: Location[];
    forward: Location[];
}

interface NavigationState {
    tabs: Tab[];
    activeTabId: string;
}

const LIMIT = 50;

function createTab(location: Location): Tab {
    return { id: crypto.randomUUID(), location, back: [], forward: [] };
}

function initialState(): NavigationState {
    const tab = createTab({ kind: "new", projectId: null });
    return { tabs: [tab], activeTabId: tab.id };
}

// Only the open tabs persist; their Back/Forward history is session-only.
export const useNavigation = create<NavigationState>()(
    persist(initialState, {
        name: "kune.tabs",
        partialize: ({ tabs, activeTabId }) => ({
            tabs: tabs.map(({ id, location }) => ({ id, location })),
            activeTabId
        }),
        merge: (persisted, current) => {
            const saved = persisted as { tabs?: Pick<Tab, "id" | "location">[]; activeTabId?: string } | undefined;
            const tabs = (saved?.tabs ?? [])
                .filter((tab) => typeof tab?.id === "string" && isLocation(tab.location))
                .map((tab) => ({ ...tab, back: [], forward: [] }));
            if (tabs.length === 0) return current;
            const activeTabId = tabs.find((tab) => tab.id === saved?.activeTabId)?.id ?? tabs[0].id;
            return { ...current, tabs, activeTabId };
        }
    })
);

export function useActiveTab(): Tab {
    return useNavigation((s) => s.tabs.find((tab) => tab.id === s.activeTabId) ?? s.tabs[0]);
}

// Focuses the thread's tab if one is open; otherwise opens it here, or in a new tab with `newTab`.
export function openThread(threadId: string, { newTab = false } = {}): void {
    const location: Location = { kind: "thread", threadId };
    const open = findTab(location);
    if (open) activateTab(open.id);
    else if (newTab) openTab(location);
    else navigate(location);
}

// Shows the new thread view, for `projectId` if given, reusing a tab that already shows one.
export function newThread(projectId?: string): void {
    const location: Location = { kind: "new", projectId: projectId ?? useProjects.getState().selectedId };
    const open = activeTab().location.kind === "new" ? activeTab() : findTab(location, true);
    if (!open) return openTab(location);
    activateTab(open.id);
    navigate(location);
}

export function activateTab(tabId: string): void {
    const tab = useNavigation.getState().tabs.find((t) => t.id === tabId);
    if (!tab || tab.id === useNavigation.getState().activeTabId) return;
    useNavigation.setState({ activeTabId: tab.id });
    show(tab.location);
}

export function activateTabAt(index: number): void {
    const { tabs } = useNavigation.getState();
    const tab = tabs[Math.min(index, tabs.length - 1)];
    if (tab) activateTab(tab.id);
}

export function activateLastTab(): void {
    activateTabAt(Infinity);
}

export function cycleTab(offset: 1 | -1): void {
    const { tabs, activeTabId } = useNavigation.getState();
    const index = tabs.findIndex((tab) => tab.id === activeTabId);
    activateTab(tabs[(index + offset + tabs.length) % tabs.length].id);
}

export function moveTab(tabId: string, toIndex: number): void {
    useNavigation.setState((s) => {
        const tab = s.tabs.find((t) => t.id === tabId);
        if (!tab) return s;
        const rest = s.tabs.filter((t) => t.id !== tabId);
        rest.splice(Math.max(0, Math.min(toIndex, rest.length)), 0, tab);
        return { tabs: rest };
    });
}

export function closeTab(tabId: string): void {
    closeTabs([tabId]);
}

export function closeActiveTab(): void {
    closeTab(useNavigation.getState().activeTabId);
}

export function closeOtherTabs(tabId: string): void {
    closeTabs(useNavigation.getState().tabs.filter((tab) => tab.id !== tabId).map((tab) => tab.id));
}

export function closeTabsToRight(tabId: string): void {
    const { tabs } = useNavigation.getState();
    closeTabs(tabs.slice(tabs.findIndex((tab) => tab.id === tabId) + 1).map((tab) => tab.id));
}

export function closeThreadTabs(threadId: string): void {
    closeTabs(
        useNavigation
            .getState()
            .tabs.filter((tab) => tab.location.kind === "thread" && tab.location.threadId === threadId)
            .map((tab) => tab.id)
    );
}

// The last tab can't close while it shows the new thread view; that's already the empty state.
export function canClose(tabs: Tab[], tab: Tab): boolean {
    return tabs.length > 1 || tab.location.kind !== "new";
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

// Shows the active tab, then keeps its location in step with the threads and projects stores, so changing
// them directly (starting a thread, picking a project) replaces the location instead of adding a step.
export function listenTabs(): () => void {
    show(activeTab().location);
    syncActiveTab();
    const stopThreads = useThreads.subscribe((s, prev) => {
        if (s.activeId !== prev.activeId) syncActiveTab();
        if (s.threads !== prev.threads) dropMissingThreads();
    });
    const stopProjects = useProjects.subscribe((s, prev) => {
        if (s.selectedId !== prev.selectedId) syncActiveTab();
    });
    return () => {
        stopThreads();
        stopProjects();
    };
}

function activeTab(): Tab {
    const { tabs, activeTabId } = useNavigation.getState();
    return tabs.find((tab) => tab.id === activeTabId) ?? tabs[0];
}

function updateActiveTab(update: (tab: Tab) => Partial<Tab>): void {
    useNavigation.setState((s) => ({
        tabs: s.tabs.map((tab) => (tab.id === s.activeTabId ? { ...tab, ...update(tab) } : tab))
    }));
}

function findTab(location: Location, anyProject = false): Tab | undefined {
    return useNavigation
        .getState()
        .tabs.find((tab) =>
            anyProject && location.kind === "new"
                ? tab.location.kind === "new"
                : sameLocation(tab.location, location)
        );
}

function openTab(location: Location): void {
    const tab = createTab(location);
    useNavigation.setState((s) => ({ tabs: [...s.tabs, tab], activeTabId: tab.id }));
    show(location);
}

function closeTabs(ids: string[]): void {
    const { tabs, activeTabId } = useNavigation.getState();
    const closing = tabs.filter((tab) => ids.includes(tab.id) && canClose(tabs, tab));
    if (closing.length === 0) return;
    for (const tab of closing) clearDraft(newThreadDraftKey(tab.id));

    const rest = tabs.filter((tab) => !closing.includes(tab));
    if (rest.length === 0) {
        const fresh = createTab({ kind: "new", projectId: useProjects.getState().selectedId });
        useNavigation.setState({ tabs: [fresh], activeTabId: fresh.id });
        show(fresh.location);
        return;
    }
    if (rest.some((tab) => tab.id === activeTabId)) {
        useNavigation.setState({ tabs: rest });
        return;
    }
    // Like a browser: the tab that slides into the closed one's place, or the one before it at the end.
    const index = tabs.findIndex((tab) => tab.id === activeTabId);
    const next = tabs.slice(index + 1).find((tab) => rest.includes(tab)) ?? rest[rest.length - 1];
    useNavigation.setState({ tabs: rest, activeTabId: next.id });
    show(next.location);
}

// For threads gone after a database reset (deleting one closes its own tabs), so an empty (or failed) load keeps the tabs.
function dropMissingThreads(): void {
    const { threads, loaded } = useThreads.getState();
    if (!loaded || threads.length === 0) return;
    const ids = new Set(threads.map((thread) => thread.id));
    const gone = useNavigation
        .getState()
        .tabs.filter((tab) => tab.location.kind === "thread" && !ids.has(tab.location.threadId));
    if (gone.length > 0) closeTabs(gone.map((tab) => tab.id));
}

function syncActiveTab(): void {
    const here = current();
    if (!sameLocation(activeTab().location, here)) updateActiveTab(() => ({ location: here }));
}

function navigate(to: Location): void {
    const from = current();
    show(to);
    if (sameLocation(from, to)) return;
    updateActiveTab((tab) => ({ back: [...tab.back, from].slice(-LIMIT), forward: [] }));
}

// Entries for threads that no longer exist are dropped on the way.
function step(direction: "back" | "forward"): void {
    const { back, forward } = activeTab();
    const [source, target] = direction === "back" ? [back, forward] : [forward, back];
    const here = current();
    const rest = [...source];
    let to: Location | undefined;
    while ((to = rest.pop()) && (!exists(to) || sameLocation(to, here)));
    if (to) show(to);
    const pushed = to ? [...target, here].slice(-LIMIT) : target;
    updateActiveTab(() => (direction === "back" ? { back: rest, forward: pushed } : { back: pushed, forward: rest }));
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

function isLocation(value: unknown): value is Location {
    const location = value as Location | undefined;
    return location?.kind === "thread"
        ? typeof location.threadId === "string"
        : location?.kind === "new" && (location.projectId === null || typeof location.projectId === "string");
}
