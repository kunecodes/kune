import { useSettings } from "@/features/settings/store";
import { cachedThemeId } from "@/features/theme/dom";
import { getTheme } from "@/features/theme/registry";
import type { Theme } from "@/features/theme/types";

// Until settings load, the cached id keeps startup in sync with what initTheme painted.
export function useThemeId(): string {
    return useSettings((s) => (s.loaded ? s.settings.appearance.theme : cachedThemeId));
}

export function useTheme(): Theme {
    return getTheme(useThemeId());
}
