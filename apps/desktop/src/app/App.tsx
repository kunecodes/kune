import { useEffect } from "react";
import { AppShell } from "@/app/shell/AppShell";
import { useKeybindingDispatcher } from "@/features/keybindings/hooks/useKeybindingDispatcher";
import { loadSettings } from "@/features/settings/store";
import { useThemeSync } from "@/features/theme/hooks/useThemeSync";

export function App() {
    useEffect(() => {
        void loadSettings();
    }, []);
    useThemeSync();
    useKeybindingDispatcher();

    return <AppShell />;
}
