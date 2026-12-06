import type { PermissionMode } from "@kunecodes/shared";
import { create } from "zustand";
import { persist } from "zustand/middleware";

export interface PermissionModeInfo {
    id: PermissionMode;
    label: string;
    description: string;
}

// Most careful first.
export const PERMISSION_MODES: PermissionModeInfo[] = [
    {
        id: "plan",
        label: "Plan",
        description: "Explores and proposes a plan without changing anything"
    },
    {
        id: "default",
        label: "Ask",
        description: "Asks before editing files or running commands"
    },
    {
        id: "acceptEdits",
        label: "Accept edits",
        description: "Edits files freely, asks before running commands"
    },
    {
        id: "bypassPermissions",
        label: "Full access",
        description: "Edits files and runs commands without asking"
    }
];

export function permissionModeInfo(mode: PermissionMode): PermissionModeInfo {
    return PERMISSION_MODES.find((m) => m.id === mode) ?? PERMISSION_MODES[1];
}

// What new threads start in: the last pick on this device.
const useLastMode = create<{ mode: PermissionMode }>()(
    persist((): { mode: PermissionMode } => ({ mode: "default" }), {
        name: "kune.permissions",
        version: 1
    })
);

export function useLastPermissionMode(): PermissionMode {
    return useLastMode((s) => s.mode);
}

export function rememberPermissionMode(mode: PermissionMode): void {
    useLastMode.setState({ mode });
}
