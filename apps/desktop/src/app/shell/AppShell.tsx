import { Inspector } from "@/app/shell/Inspector";
import { Rail } from "@/app/shell/Rail";
import { Sidebar } from "@/app/shell/Sidebar";
import { Stage } from "@/app/shell/Stage";
import { useLayout } from "@/app/shell/store";
import { Titlebar } from "@/app/shell/Titlebar";
import { useNavigation } from "@/features/navigation/store";
import { NewThreadView } from "@/features/threads/components/NewThreadView";
import { ThreadView } from "@/features/threads/components/ThreadView";
import { newThreadDraftKey } from "@/features/threads/drafts";
import { useThreads } from "@/features/threads/store";
import { SettingsModal } from "@/features/settings/components/SettingsModal";

export function AppShell() {
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const inspectorOpen = useLayout((s) => s.inspectorOpen);
    const activeId = useThreads((s) => s.activeId);
    const activeTabId = useNavigation((s) => s.activeTabId);

    return (
        <div className="flex h-screen flex-col overflow-hidden bg-surface">
            <Titlebar />
            <div className="flex min-h-0 flex-1">
                <Rail />
                <main className="mr-1.5 mb-1.5 flex min-w-0 flex-1 overflow-hidden rounded-lg border border-border bg-bg">
                    {sidebarOpen && <Sidebar />}
                    <Stage>
                        {activeId ? (
                            <ThreadView key={activeId} threadId={activeId} />
                        ) : (
                            <NewThreadView key={activeTabId} draftKey={newThreadDraftKey(activeTabId)} />
                        )}
                    </Stage>
                    {inspectorOpen && <Inspector />}
                </main>
            </div>
            <SettingsModal />
        </div>
    );
}
