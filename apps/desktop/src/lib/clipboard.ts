import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { isTauri } from "@/lib/platform";

// WebView2 gates `navigator.clipboard.readText` behind a permission Tauri doesn't grant.
export function readClipboard(): Promise<string> {
    return (isTauri ? readText() : navigator.clipboard.readText()).catch(() => "");
}

export function writeClipboard(text: string): Promise<void> {
    return isTauri ? writeText(text) : navigator.clipboard.writeText(text);
}
