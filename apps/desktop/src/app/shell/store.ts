import { create } from "zustand";
import { persist } from "zustand/middleware";

interface LayoutState {
    sidebarOpen: boolean;
    sidebarView: string;
    inspectorOpen: boolean;
    toggleSidebar: () => void;
    toggleInspector: () => void;
    showView: (id: string) => void;
}

export const useLayout = create<LayoutState>()(
    persist(
        (set) => ({
            sidebarOpen: true,
            sidebarView: "threads",
            inspectorOpen: false,
            toggleSidebar: () => set((s) => ({ sidebarOpen: !s.sidebarOpen })),
            toggleInspector: () => set((s) => ({ inspectorOpen: !s.inspectorOpen })),
            showView: (id) =>
                set((s) =>
                    s.sidebarOpen && s.sidebarView === id
                        ? { sidebarOpen: false }
                        : { sidebarOpen: true, sidebarView: id },
                ),
        }),
        {
            name: "kune.layout",
            partialize: ({ sidebarOpen, sidebarView, inspectorOpen }) => ({ sidebarOpen, sidebarView, inspectorOpen }),
        },
    ),
);
