import { DEFAULT_SETTINGS } from "@kunecodes/shared";
import { getTheme } from "@/features/theme/registry";
import type { Theme } from "@/features/theme/types";

const CACHE_KEY = "kune.theme";

// Settings load asynchronously; the last theme id is cached so startup paints the right theme.
export const cachedThemeId = localStorage.getItem(CACHE_KEY) ?? DEFAULT_SETTINGS.appearance.theme;

export function cacheThemeId(id: string): void {
    localStorage.setItem(CACHE_KEY, id);
}

// Sets --theme-<token> on :root; index.css maps them to the Tailwind --color-* tokens.
export function applyTheme(theme: Theme): void {
    const root = document.documentElement;
    const restoreTransitions = root.dataset.theme ? suppressTransitions() : undefined;
    for (const [token, value] of Object.entries(theme.colors)) root.style.setProperty(`--theme-${token}`, value);
    root.style.colorScheme = theme.appearance;
    root.dataset.theme = theme.id;
    restoreTransitions?.();
}

export function initTheme(): void {
    applyTheme(getTheme(cachedThemeId));
}

// Without this, elements with color transitions fade while the rest snaps to the new theme.
function suppressTransitions(): () => void {
    const style = document.createElement("style");
    style.textContent = "*,*::before,*::after{transition:none!important}";
    document.head.appendChild(style);
    return () => {
        void getComputedStyle(document.body).color;
        requestAnimationFrame(() => style.remove());
    };
}
