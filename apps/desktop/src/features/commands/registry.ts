import { useLayout } from "@/app/shell/store";
import { addProject } from "@/features/projects/store";
import { useSettings } from "@/features/settings/store";
import { isMac } from "@/lib/platform";

export interface Command {
    id: string;
    title: string;
    description: string;
    category: string;
    keybinding?: string | { mac?: string; other?: string };
    repeat?: boolean;
    run: () => unknown;
}

export const COMMANDS: Command[] = [
    {
        id: "settings.open",
        title: "Open settings",
        description: "Show or hide this settings window",
        category: "General",
        keybinding: "Mod+,",
        run: () => {
            const { modalOpen, setModalOpen } = useSettings.getState();
            setModalOpen(!modalOpen);
        }
    },
    {
        id: "project.add",
        title: "Add project",
        description: "Pick a folder to start threads in",
        category: "Projects",
        keybinding: "Mod+O",
        run: () => addProject()
    },
    {
        id: "sidebar.toggle",
        title: "Toggle sidebar",
        description: "Show or hide the sidebar",
        category: "View",
        keybinding: "Mod+B",
        run: () => useLayout.getState().toggleSidebar()
    },
    {
        id: "inspector.toggle",
        title: "Toggle inspector",
        description: "Show or hide the inspector on the right",
        category: "View",
        keybinding: "Mod+Alt+B",
        run: () => useLayout.getState().toggleInspector()
    },
    {
        id: "window.refresh",
        title: "Refresh window",
        description: "Reload the app window",
        category: "View",
        keybinding: "Mod+R",
        run: () => window.location.reload()
    }
];

const COMMANDS_BY_ID = new Map(COMMANDS.map((command) => [command.id, command]));

export function getCommand(id: string): Command | undefined {
    return COMMANDS_BY_ID.get(id);
}

export function defaultKeybinding(command: Command): string | null {
    const { keybinding } = command;
    if (typeof keybinding === "string") return keybinding;
    return (isMac ? keybinding?.mac : keybinding?.other) ?? null;
}

export function runCommand(command: Command): void {
    Promise.resolve()
        .then(command.run)
        .catch((err) => console.error(`command ${command.id} failed`, err));
}
