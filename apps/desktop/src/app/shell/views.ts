import type { ComponentType } from "react";
import { ChatsTeardropIcon, type Icon } from "@phosphor-icons/react";
import { ThreadsPanel } from "@/features/threads/components/ThreadsPanel";

export interface SidebarView {
    id: string;
    title: string;
    icon: Icon;
    panel: ComponentType;
}

export const SIDEBAR_VIEWS: SidebarView[] = [{ id: "threads", title: "Threads", icon: ChatsTeardropIcon, panel: ThreadsPanel }];

export function getSidebarView(id: string): SidebarView {
    return SIDEBAR_VIEWS.find((view) => view.id === id) ?? SIDEBAR_VIEWS[0];
}
