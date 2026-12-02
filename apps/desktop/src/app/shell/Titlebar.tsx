import { WindowControls } from "@/app/shell/WindowControls";
import { useWindowState } from "@/hooks/useWindowState";
import { isMac } from "@/lib/platform";

/**
 * Room for macOS's native traffic lights (x=14 in `tauri.macos.conf.json`,
 * three 14pt buttons ~23pt apart). They hide in fullscreen, so the space goes too.
 */
const MAC_TRAFFIC_LIGHTS = "w-[76px]";

export function Titlebar() {
    const { fullscreen } = useWindowState();

    return (
        <header data-tauri-drag-region className="flex h-9 shrink-0 select-none items-center">
            {isMac && !fullscreen && <div data-tauri-drag-region className={`h-full shrink-0 ${MAC_TRAFFIC_LIGHTS}`} />}
            <div data-tauri-drag-region className="h-full min-w-0 flex-1" />
            {!isMac && <WindowControls />}
        </header>
    );
}
