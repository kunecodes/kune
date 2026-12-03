import type { ComponentType } from "react";
import { ChatsCircleIcon, type Icon } from "@phosphor-icons/react";
import { ChatsPanel } from "@/features/chats/components/ChatsPanel";

export interface SidebarView {
    id: string;
    title: string;
    icon: Icon;
    panel: ComponentType;
}

export const SIDEBAR_VIEWS: SidebarView[] = [{ id: "chats", title: "Chats", icon: ChatsCircleIcon, panel: ChatsPanel }];

export function getSidebarView(id: string): SidebarView {
    return SIDEBAR_VIEWS.find((view) => view.id === id) ?? SIDEBAR_VIEWS[0];
}
