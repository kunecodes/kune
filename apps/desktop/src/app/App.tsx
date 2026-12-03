import { useEffect } from "react";
import { AppShell } from "@/app/shell/AppShell";
import { useKeybindingDispatcher } from "@/features/keybindings/hooks/useKeybindingDispatcher";
import { loadSettings } from "@/features/settings/store";

export function App() {
    useEffect(() => {
        void loadSettings();
    }, []);
    useKeybindingDispatcher();

    return <AppShell />;
}
