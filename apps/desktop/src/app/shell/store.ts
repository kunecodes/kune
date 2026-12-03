import { create } from "zustand";
import { persist } from "zustand/middleware";

interface LayoutState {
    sidebarOpen: boolean;
    sidebarView: string;
    toggleSidebar: () => void;
    showView: (id: string) => void;
}

export const useLayout = create<LayoutState>()(
    persist(
        (set) => ({
            sidebarOpen: true,
            sidebarView: "chats",
            toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
            showView: (id) =>
                set((s) =>
                    s.sidebarOpen && s.sidebarView === id
                        ? { sidebarOpen: false }
                        : { sidebarOpen: true, sidebarView: id },
                ),
        }),
        {
            name: "kune.layout",
            partialize: ({ sidebarOpen, sidebarView }) => ({ sidebarOpen, sidebarView }),
        },
    ),
);
