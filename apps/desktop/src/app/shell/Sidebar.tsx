import { useLayout } from "@/app/shell/store";
import { getSidebarView } from "@/app/shell/views";
import { ResizablePanel } from "@/ui";

export function Sidebar() {
    const { panel: Panel } = getSidebarView(useLayout((s) => s.sidebarView));

    return (
        <ResizablePanel side="left" storageKey="sidebar" defaultSize={256} minSize={224} maxSize={480}>
            <Panel />
        </ResizablePanel>
    );
}
