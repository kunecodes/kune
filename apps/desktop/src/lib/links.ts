import { isTauri } from "@/lib/platform";

// In the browser on the user's machine, never inside the app's webview.
export function openLink(url: string) {
    if (isTauri) void import("@tauri-apps/plugin-opener").then(({ openUrl }) => openUrl(url));
    else window.open(url, "_blank", "noopener");
}
