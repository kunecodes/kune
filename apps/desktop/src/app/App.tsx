import { useEffect } from "react";
import { AppContextMenu } from "@/app/AppContextMenu";
import { AppShell } from "@/app/shell/AppShell";
import { useKeybindingDispatcher } from "@/features/keybindings/hooks/useKeybindingDispatcher";
import { loadSettings } from "@/features/settings/store";
import { useThemeSync } from "@/features/theme/hooks/useThemeSync";
import { ModalStack } from "@/ui";

export function App() {
    useEffect(() => {
        void loadSettings();
    }, []);
    useThemeSync();
    useKeybindingDispatcher();

    return (
        <AppContextMenu>
            <ModalStack>
                <AppShell />
            </ModalStack>
        </AppContextMenu>
    );
}
