import { InspectorToggle } from "@/app/shell/InspectorToggle";
import { NavControls } from "@/app/shell/NavControls";
import { WindowControls } from "@/app/shell/WindowControls";
import { TabBar } from "@/features/navigation/components/TabBar";
import { useWindowState } from "@/hooks/useWindowState";
import { isMac } from "@/lib/platform";

export function Titlebar() {
    const { fullscreen } = useWindowState();

    return (
        <header data-tauri-drag-region className="flex h-9 shrink-0 select-none items-center">
            {isMac && !fullscreen && <div data-tauri-drag-region className="h-full shrink-0 w-19" />}
            <NavControls />
            <TabBar />
            {/* Never shrinks away, so the window stays draggable however many tabs are open. */}
            <div data-tauri-drag-region className="h-full min-w-16 flex-1" />
            <InspectorToggle />
            {!isMac && <WindowControls />}
        </header>
    );
}
