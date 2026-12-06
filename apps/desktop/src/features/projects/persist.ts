import { PROJECTS_VERSION, Projects, type Project } from "@kunecodes/shared";
import { homeDir } from "@tauri-apps/api/path";
import { open } from "@tauri-apps/plugin-dialog";
import { backend } from "@/lib/backend";
import { isTauri } from "@/lib/platform";

const DEV_KEY = "kune.projects";

export async function readProjects(): Promise<Project[]> {
    const raw = await backend<unknown>("projects_read", undefined, () =>
        JSON.parse(localStorage.getItem(DEV_KEY) ?? "null"),
    );
    const list = typeof raw === "object" && raw !== null ? (raw as { projects?: unknown }).projects : undefined;
    return Projects.parse(list);
}

export function writeProjects(projects: Project[]): Promise<void> {
    const value = { version: PROJECTS_VERSION, projects };
    return backend<void>("projects_write", { value }, () => {
        localStorage.setItem(DEV_KEY, JSON.stringify(value));
    });
}

export function findMissing(paths: string[]): Promise<string[]> {
    return backend<string[]>("projects_missing", { paths }, () => []);
}

export function findIcons(paths: string[]): Promise<Record<string, string>> {
    return backend<Record<string, string>>("projects_icons", { paths }, () => ({}));
}

export function findHome(): Promise<string | null> {
    if (!isTauri) return Promise.resolve(null);
    return homeDir().catch(() => null);
}

export async function pickFolder(): Promise<string | null> {
    if (!isTauri) return window.prompt("Project folder path")?.trim() || null;
    const picked = await open({ directory: true, multiple: false, title: "Add project" });
    return typeof picked === "string" ? picked : null;
}
