import { Inspector } from "@/app/shell/Inspector";
import { Rail } from "@/app/shell/Rail";
import { Sidebar } from "@/app/shell/Sidebar";
import { Stage } from "@/app/shell/Stage";
import { useLayout } from "@/app/shell/store";
import { Titlebar } from "@/app/shell/Titlebar";
import { NewThreadView } from "@/features/threads/components/NewThreadView";
import { SettingsModal } from "@/features/settings/components/SettingsModal";

export function AppShell() {
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const inspectorOpen = useLayout((s) => s.inspectorOpen);

    return (
        <div className="flex h-screen flex-col overflow-hidden bg-surface">
            <Titlebar />
            <div className="flex min-h-0 flex-1">
                <Rail />
                <main className="mr-1.5 mb-1.5 flex min-w-0 flex-1 overflow-hidden rounded-lg border border-border bg-bg">
                    {sidebarOpen && <Sidebar />}
                    <Stage>
                        <NewThreadView />
                    </Stage>
                    {inspectorOpen && <Inspector />}
                </main>
            </div>
            <SettingsModal />
        </div>
    );
}
