import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

export type WindowState = {
    maximized: boolean;
    fullscreen: boolean;
};

export function useWindowState(): WindowState {
    const [state, setState] = useState<WindowState>({ maximized: false, fullscreen: false });

    useEffect(() => {
        if (!isTauri()) return;

        const win = getCurrentWindow();
        let cancelled = false;

        const sync = async () => {
            const [maximized, fullscreen] = await Promise.all([win.isMaximized(), win.isFullscreen()]);
            if (cancelled) return;
            setState((prev) =>
                prev.maximized === maximized && prev.fullscreen === fullscreen ? prev : { maximized, fullscreen },
            );
        };

        sync();
        // Maximize, restore and fullscreen all fire a resize, so one listener covers every case.
        const unlisten = win.onResized(sync);

        return () => {
            cancelled = true;
            unlisten.then((off) => off());
        };
    }, []);

    return state;
}
