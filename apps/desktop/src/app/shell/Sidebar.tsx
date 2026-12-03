import { ResizablePanel } from "@/ui";

export function Sidebar() {
    return (
        <ResizablePanel
            side="left"
            storageKey="sidebar"
            defaultSize={256}
            minSize={224}
            maxSize={480}
        />
    );
}
