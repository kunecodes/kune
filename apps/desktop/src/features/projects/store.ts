import type { Project } from "@kunecodes/shared";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { findHome, findIcons, findMissing, pickFolder, readProjects, writeProjects } from "@/features/projects/persist";
import { folderName, samePath } from "@/features/projects/paths";

interface ProjectsState {
    projects: Project[];
    loaded: boolean;
    selectedId: string | null;
    collapsed: Record<string, boolean>;
    missing: Record<string, boolean>;
    // Icon data URLs by project id, found on startup and when a project is added.
    icons: Record<string, string>;
    home: string | null;
    select: (id: string) => void;
    setCollapsed: (id: string, collapsed: boolean) => void;
    remove: (id: string) => void;
}

export const useProjects = create<ProjectsState>()(
    persist(
        (set, get) => ({
            projects: [],
            loaded: false,
            selectedId: null,
            collapsed: {},
            missing: {},
            icons: {},
            home: null,
            select: (selectedId) => set({ selectedId }),
            setCollapsed: (id, value) =>
                set((s) => {
                    const { [id]: _, ...collapsed } = s.collapsed;
                    return { collapsed: value ? { ...collapsed, [id]: true } : collapsed };
                }),
            remove: (id) => {
                const { projects, selectedId, collapsed, icons } = get();
                const next = projects.filter((project) => project.id !== id);
                const { [id]: _, ...rest } = collapsed;
                const { [id]: __, ...restIcons } = icons;
                set({
                    projects: next,
                    collapsed: rest,
                    icons: restIcons,
                    selectedId: selectedId === id ? (next[0]?.id ?? null) : selectedId,
                });
                save();
            },
        }),
        {
            name: "kune.projects.ui",
            partialize: ({ selectedId, collapsed }) => ({ selectedId, collapsed }),
        },
    ),
);

export function useSelectedProject(): Project | null {
    return useProjects((s) => s.projects.find((project) => project.id === s.selectedId) ?? s.projects[0] ?? null);
}

function save() {
    if (!useProjects.getState().loaded) return;
    writeProjects(useProjects.getState().projects).catch((err) => console.error("projects: save failed", err));
}

let loading: Promise<void> | undefined;

export function loadProjects(): Promise<void> {
    loading ??= readProjects()
        .then((projects) => {
            useProjects.setState({ projects, loaded: true });
            void loadIcons(projects);
            void findHome().then((home) => useProjects.setState({ home }));
            return refreshMissing();
        })
        .catch((err) => {
            console.error("projects: load failed", err);
            useProjects.setState({ loaded: true });
        });
    return loading;
}

async function loadIcons(projects: Project[]): Promise<void> {
    try {
        const byPath = await findIcons(projects.map((project) => project.path));
        const found = projects.flatMap((p) => (byPath[p.path] ? [[p.id, byPath[p.path]] as const] : []));
        useProjects.setState((s) => ({ icons: { ...s.icons, ...Object.fromEntries(found) } }));
    } catch (err) {
        console.error("projects: icon lookup failed", err);
    }
}

export async function refreshMissing(): Promise<void> {
    const { projects } = useProjects.getState();
    const gone = new Set(await findMissing(projects.map((project) => project.path)));
    useProjects.setState({
        missing: Object.fromEntries(projects.filter((p) => gone.has(p.path)).map((p) => [p.id, true])),
    });
}

export async function addProject(): Promise<void> {
    await loadProjects();
    const path = await pickFolder();
    if (!path) return;

    const { projects, setCollapsed } = useProjects.getState();
    const existing = projects.find((project) => samePath(project.path, path));
    if (existing) {
        useProjects.setState({ selectedId: existing.id });
        setCollapsed(existing.id, false);
        return;
    }

    const project: Project = { id: crypto.randomUUID(), name: folderName(path), path, addedAt: Date.now() };
    useProjects.setState({ projects: [...projects, project], selectedId: project.id });
    save();
    void refreshMissing();
    void loadIcons([project]);
}
