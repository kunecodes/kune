import { ResizablePanel } from "@/ui";

export function Inspector() {
    return (
        <ResizablePanel
            side="right"
            storageKey="inspector"
            defaultSize={360}
            minSize={280}
            maxSize={720}
            className="ml-auto"
        >
            <div className="flex h-full flex-col">
                <header className="flex h-9 shrink-0 items-center px-3 text-xs font-medium text-muted">Inspector</header>
            </div>
        </ResizablePanel>
    );
}
