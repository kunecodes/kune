import { create } from "zustand";
import { persist } from "zustand/middleware";

interface LayoutState {
    sidebarOpen: boolean;
    toggleSidebar: () => void;
}

export const useLayout = create<LayoutState>()(
    persist(
        (set) => ({
            sidebarOpen: true,
            toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
        }),
        { name: "kune.layout", partialize: ({ sidebarOpen }) => ({ sidebarOpen }) },
    ),
);
