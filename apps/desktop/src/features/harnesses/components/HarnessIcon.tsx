import type { ComponentType, SVGProps } from "react";
import { ClaudeIcon } from "@/features/harnesses/icons/ClaudeIcon";
import { cn } from "@/lib/cn";

// Brand colors stay the same in every theme, so they're not theme tokens.
const icons = {
    claude: { label: "Claude", icon: ClaudeIcon, color: "text-[#D97757]" },
} satisfies Record<string, { label: string; icon: ComponentType<SVGProps<SVGSVGElement>>; color: string }>;

export type HarnessId = keyof typeof icons;

export const HARNESS_IDS = Object.keys(icons) as HarnessId[];

export function harnessLabel(harness: string): string {
    return icons[harness as HarnessId]?.label ?? harness;
}

export function HarnessIcon({ harness, className }: { harness: HarnessId | (string & {}); className?: string }) {
    const entry = icons[harness as HarnessId];
    if (!entry) return null;
    const { label, icon: Icon, color } = entry;
    return <Icon role="img" aria-label={label} className={cn("shrink-0", color, className)} />;
}
