import { useEffect } from "react";
import { useSettings } from "@/features/settings/store";
import { isMac } from "@/lib/platform";

export function useSettingsShortcut() {
    useEffect(() => {
        function onKeyDown(event: KeyboardEvent) {
            if (event.key !== "," || !(isMac ? event.metaKey : event.ctrlKey)) return;
            event.preventDefault();
            const { modalOpen, setModalOpen } = useSettings.getState();
            setModalOpen(!modalOpen);
        }
        window.addEventListener("keydown", onKeyDown);
        return () => window.removeEventListener("keydown", onKeyDown);
    }, []);
}
