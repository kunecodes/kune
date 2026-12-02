import { Rail } from "@/app/shell/Rail";
import { Titlebar } from "@/app/shell/Titlebar";

export function AppShell() {
    return (
        <div className="flex h-screen flex-col overflow-hidden bg-surface">
            <Titlebar />
            <div className="flex min-h-0 flex-1">
                <Rail />
                <main className="mr-1.5 mb-1.5 min-w-0 flex-1 overflow-hidden rounded-lg border border-border bg-bg" />
            </div>
        </div>
    );
}
