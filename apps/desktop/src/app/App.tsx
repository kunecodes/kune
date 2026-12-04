import { useEffect } from "react";
import { AppContextMenu } from "@/app/AppContextMenu";
import { AppShell } from "@/app/shell/AppShell";
import { useKeybindingDispatcher } from "@/features/keybindings/hooks/useKeybindingDispatcher";
import { loadProjects, refreshMissing } from "@/features/projects/store";
import { loadSettings } from "@/features/settings/store";
import { useThemeSync } from "@/features/theme/hooks/useThemeSync";
import { ModalStack, ToastProvider } from "@/ui";

export function App() {
    useEffect(() => {
        void loadSettings();
        void loadProjects();
        const onFocus = () => void refreshMissing();
        window.addEventListener("focus", onFocus);
        return () => window.removeEventListener("focus", onFocus);
    }, []);
    useThemeSync();
    useKeybindingDispatcher();

    return (
        <AppContextMenu>
            <ToastProvider>
                <ModalStack>
                    <AppShell />
                </ModalStack>
            </ToastProvider>
        </AppContextMenu>
    );
}
