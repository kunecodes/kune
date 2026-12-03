export type ThemeAppearance = "dark" | "light";

// Every theme defines all of these. Each becomes the Tailwind color `--color-<token>` (bg-bg, text-muted, …).
export interface ThemeColors {
    bg: string;
    surface: string;
    raised: string;
    hover: string;
    border: string;
    text: string;
    muted: string;
    accent: string;
    "accent-fg": string;
    success: string;
    danger: string;
    warning: string;
    info: string;
    shadow: string;
    overlay: string;
    shimmer: string;
}

export interface Theme {
    id: string;
    name: string;
    appearance: ThemeAppearance;
    colors: ThemeColors;
}
