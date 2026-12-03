import { useLayoutEffect } from "react";
import { applyTheme, cacheThemeId } from "@/features/theme/dom";
import { useTheme } from "@/features/theme/hooks/useTheme";

export function useThemeSync(): void {
    const theme = useTheme();

    useLayoutEffect(() => {
        applyTheme(theme);
        cacheThemeId(theme.id);
    }, [theme]);
}
