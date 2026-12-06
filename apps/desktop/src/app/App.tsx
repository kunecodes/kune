import { useEffect } from "react";
import { AppContextMenu } from "@/app/AppContextMenu";
import { AppShell } from "@/app/shell/AppShell";
import { useKeybindingDispatcher } from "@/features/keybindings/hooks/useKeybindingDispatcher";
import { listenMouseNavigation } from "@/features/navigation/store";
import { loadProjects, refreshMissing } from "@/features/projects/store";
import { loadSettings } from "@/features/settings/store";
import { useThemeSync } from "@/features/theme/hooks/useThemeSync";
import { listenThreadEvents, loadThreads } from "@/features/threads/store";
import { ModalStack, ToastProvider } from "@/ui";

export function App() {
    useEffect(() => {
        void loadSettings();
        void loadProjects();
        void loadThreads();
        const stopEvents = listenThreadEvents();
        const stopMouse = listenMouseNavigation();
        const onFocus = () => void refreshMissing();
        window.addEventListener("focus", onFocus);
        return () => {
            stopEvents();
            stopMouse();
            window.removeEventListener("focus", onFocus);
        };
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
