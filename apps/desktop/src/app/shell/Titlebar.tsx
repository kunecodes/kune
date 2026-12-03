import { InspectorToggle } from "@/app/shell/InspectorToggle";
import { NavControls } from "@/app/shell/NavControls";
import { WindowControls } from "@/app/shell/WindowControls";
import { useWindowState } from "@/hooks/useWindowState";
import { isMac } from "@/lib/platform";

export function Titlebar() {
    const { fullscreen } = useWindowState();

    return (
        <header data-tauri-drag-region className="flex h-9 shrink-0 select-none items-center">
            {isMac && !fullscreen && <div data-tauri-drag-region className="h-full shrink-0 w-19" />}
            <NavControls />
            <div data-tauri-drag-region className="h-full min-w-0 flex-1" />
            <InspectorToggle />
            {!isMac && <WindowControls />}
        </header>
    );
}
