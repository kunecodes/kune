import { isTauri as detectTauri } from "@tauri-apps/api/core";

export type Platform = "macos" | "windows" | "linux";

function detectPlatform(): Platform {
    const ua = navigator.userAgent;
    if (ua.includes("Mac")) return "macos";
    if (ua.includes("Win")) return "windows";
    return "linux";
}

export const platform = detectPlatform();
export const isMac = platform === "macos";
export const isWindows = platform === "windows";
export const isLinux = platform === "linux";
export const isTauri = detectTauri();
