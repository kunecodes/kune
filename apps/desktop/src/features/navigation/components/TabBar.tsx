import { NotePencilIcon, PlusIcon, XIcon } from "@phosphor-icons/react";
import { type DragEvent, useEffect, useRef, useState } from "react";
import { useShortcutText } from "@/features/keybindings/bindings";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import {
    activateTab,
    canClose,
    closeOtherTabs,
    closeTab,
    closeTabsToRight,
    moveTab,
    newThread,
    type Tab,
    useNavigation
} from "@/features/navigation/store";
import { useProjects } from "@/features/projects/store";
import { ThreadMenuItems } from "@/features/threads/components/ThreadMenuItems";
import { threadTitle } from "@/features/threads/search";
import { useThreads, useThreadStatus } from "@/features/threads/store";
import { cn } from "@/lib/cn";
import { Button, ContextMenu, Tooltip } from "@/ui";

const DRAG_TYPE = "application/x-kune-tab";

export function TabBar() {
    const tabs = useNavigation((s) => s.tabs);
    const activeTabId = useNavigation((s) => s.activeTabId);
    const newShortcut = useShortcutText("tab.new");
    const [drop, setDrop] = useState<number | null>(null);
    const listRef = useRef<HTMLDivElement>(null);

    useEffect(() => {
        listRef.current
            ?.querySelector(`[data-tab-id="${activeTabId}"]`)
            ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }, [activeTabId, tabs.length]);

    const dropIndex = (event: DragEvent, index: number) => {
        const rect = event.currentTarget.getBoundingClientRect();
        return event.clientX < rect.left + rect.width / 2 ? index : index + 1;
    };

    return (
        <div data-tauri-drag-region className="flex h-full min-w-0 items-center gap-0.5 pl-1.5">
            <div
                ref={listRef}
                data-tauri-drag-region
                role="tablist"
                aria-label="Open threads"
                onDragLeave={(event) => {
                    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDrop(null);
                }}
                className="flex min-w-0 items-center gap-0.5 overflow-x-auto [&::-webkit-scrollbar]:hidden"
            >
                {tabs.map((tab, index) => (
                    <TabItem
                        key={tab.id}
                        tab={tab}
                        active={tab.id === activeTabId}
                        closable={canClose(tabs, tab)}
                        dropBefore={drop === index}
                        dropAfter={drop === tabs.length && index === tabs.length - 1}
                        onDragOver={(event) => {
                            if (!event.dataTransfer.types.includes(DRAG_TYPE)) return;
                            event.preventDefault();
                            event.dataTransfer.dropEffect = "move";
                            setDrop(dropIndex(event, index));
                        }}
                        onDrop={(event) => {
                            const id = event.dataTransfer.getData(DRAG_TYPE);
                            setDrop(null);
                            if (!id) return;
                            event.preventDefault();
                            const to = dropIndex(event, index);
                            const from = tabs.findIndex((t) => t.id === id);
                            moveTab(id, from < to ? to - 1 : to);
                        }}
                        onDragEnd={() => setDrop(null)}
                    />
                ))}
            </div>
            <Tooltip side="bottom" content="New thread" shortcut={newShortcut}>
                <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label="New thread"
                    onClick={() => newThread()}
                    className="size-6 text-muted hover:text-text"
                >
                    <PlusIcon />
                </Button>
            </Tooltip>
        </div>
    );
}

interface TabItemProps {
    tab: Tab;
    active: boolean;
    closable: boolean;
    dropBefore: boolean;
    dropAfter: boolean;
    onDragOver: (event: DragEvent<HTMLDivElement>) => void;
    onDrop: (event: DragEvent<HTMLDivElement>) => void;
    onDragEnd: () => void;
}

function TabItem({ tab, active, closable, dropBefore, dropAfter, ...drag }: TabItemProps) {
    const { location } = tab;
    const thread = useThreads((s) =>
        location.kind === "thread" ? s.threads.find((t) => t.id === location.threadId) : undefined
    );
    const project = useProjects((s) =>
        location.kind === "new" ? s.projects.find((p) => p.id === location.projectId) : undefined
    );
    const status = useThreadStatus(location.kind === "thread" ? location.threadId : "");
    const marked = thread !== undefined && (status === "input" || status === "unread");
    const title = thread ? threadTitle(thread) : location.kind === "new" ? "New thread" : "Thread";
    const tooltip = location.kind === "new" && project ? `New thread in ${project.name}` : title;

    return (
        <ContextMenu>
            <ContextMenu.Trigger
                data-tab-id={tab.id}
                draggable
                onDragStart={(event) => {
                    event.dataTransfer.setData(DRAG_TYPE, tab.id);
                    event.dataTransfer.effectAllowed = "move";
                }}
                onMouseDown={(event) => {
                    if (event.button === 1) event.preventDefault();
                }}
                onAuxClick={(event) => {
                    if (event.button === 1 && closable) closeTab(tab.id);
                }}
                {...drag}
                className={cn(
                    "group/tab relative flex h-7 w-44 min-w-24 shrink rounded-md text-sm text-muted",
                    "transition-[color,background-color]",
                    active ? "bg-raised text-text" : "hover:bg-raised/50 hover:text-text",
                    "before:absolute before:inset-y-1 before:-left-0.5 before:w-0.5 before:rounded-full before:bg-accent before:opacity-0",
                    "after:absolute after:inset-y-1 after:-right-0.5 after:w-0.5 after:rounded-full after:bg-accent after:opacity-0",
                    dropBefore && "before:opacity-100",
                    dropAfter && "after:opacity-100"
                )}
            >
                <Tooltip side="bottom" content={tooltip}>
                    <button
                        type="button"
                        role="tab"
                        aria-selected={active}
                        onClick={() => activateTab(tab.id)}
                        className={cn(
                            "flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md pl-2 text-left outline-none",
                            "focus-visible:ring-1 focus-visible:ring-accent",
                            closable ? "pr-7" : "pr-2"
                        )}
                    >
                        <span className="flex size-4 shrink-0 items-center justify-center">
                            {thread && <HarnessIcon harness={thread.harness} className="size-3" />}
                            {location.kind === "new" && <NotePencilIcon className="size-3.5" />}
                        </span>
                        <span
                            className={cn(
                                "min-w-0 flex-1 truncate",
                                status === "running" && "shimmer text-muted"
                            )}
                        >
                            {title}
                        </span>
                    </button>
                </Tooltip>
                {closable && (
                    <span className="absolute top-1/2 right-0.5 flex size-6 -translate-y-1/2 items-center justify-center">
                        {marked && (
                            <span
                                aria-label={status === "input" ? "Needs input" : "Unread"}
                                className={cn(
                                    "size-1.5 rounded-full group-hover/tab:hidden group-focus-within/tab:hidden",
                                    status === "input" ? "bg-warning" : "bg-accent"
                                )}
                            />
                        )}
                        <Button
                            variant="ghost"
                            size="icon-xs"
                            aria-label={`Close ${title}`}
                            onClick={() => closeTab(tab.id)}
                            className={cn(
                                "absolute size-5 text-muted hover:bg-hover hover:text-text",
                                "group-hover/tab:opacity-100 group-focus-within/tab:opacity-100",
                                active && !marked ? "opacity-100" : "opacity-0"
                            )}
                        >
                            <XIcon className="size-3" />
                        </Button>
                    </span>
                )}
            </ContextMenu.Trigger>
            <ContextMenu.Content>
                <TabMenuItems tab={tab} closable={closable} />
                {thread && (
                    <>
                        <ContextMenu.Separator />
                        <ThreadMenuItems thread={thread} />
                    </>
                )}
            </ContextMenu.Content>
        </ContextMenu>
    );
}

function TabMenuItems({ tab, closable }: { tab: Tab; closable: boolean }) {
    const closeShortcut = useShortcutText("tab.close");
    const others = useNavigation((s) => s.tabs.length > 1);
    const toRight = useNavigation((s) => s.tabs.at(-1)?.id !== tab.id);

    return (
        <>
            <ContextMenu.Item disabled={!closable} onClick={() => closeTab(tab.id)}>
                <XIcon />
                Close tab
                {closeShortcut && <ContextMenu.Shortcut>{closeShortcut}</ContextMenu.Shortcut>}
            </ContextMenu.Item>
            <ContextMenu.Item inset disabled={!others} onClick={() => closeOtherTabs(tab.id)}>
                Close other tabs
            </ContextMenu.Item>
            <ContextMenu.Item inset disabled={!toRight} onClick={() => closeTabsToRight(tab.id)}>
                Close tabs to the right
            </ContextMenu.Item>
        </>
    );
}
