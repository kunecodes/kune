import { Rail } from "@/app/shell/Rail";
import { Sidebar } from "@/app/shell/Sidebar";
import { Titlebar } from "@/app/shell/Titlebar";
import { SettingsModal } from "@/features/settings/components/SettingsModal";

export function AppShell() {
    return (
        <div className="flex h-screen flex-col overflow-hidden bg-surface">
            <Titlebar />
            <div className="flex min-h-0 flex-1">
                <Rail />
                <main className="mr-1.5 mb-1.5 flex min-w-0 flex-1 overflow-hidden rounded-lg border border-border bg-bg">
                    <Sidebar />
                </main>
            </div>
            <SettingsModal />
        </div>
    );
}
