import { DEFAULT_SETTINGS } from "@kunecodes/shared";
import { kuneDark } from "@/features/theme/themes/kune-dark";
import { kuneLight } from "@/features/theme/themes/kune-light";
import type { Theme } from "@/features/theme/types";

export const THEMES: Theme[] = [kuneDark, kuneLight];

const THEMES_BY_ID = new Map(THEMES.map((theme) => [theme.id, theme]));

const DEFAULT_THEME = THEMES_BY_ID.get(DEFAULT_SETTINGS.appearance.theme) ?? kuneDark;

// Unknown ids (e.g. a removed theme) fall back to the default theme.
export function getTheme(id: string): Theme {
    return THEMES_BY_ID.get(id) ?? DEFAULT_THEME;
}
