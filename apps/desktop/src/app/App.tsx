import { useEffect } from "react";
import { AppShell } from "@/app/shell/AppShell";
import { loadSettings } from "@/features/settings/store";

export function App() {
    useEffect(() => {
        void loadSettings();
    }, []);

    return <AppShell />;
}
