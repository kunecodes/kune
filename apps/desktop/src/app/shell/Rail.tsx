import { GearSixIcon, type Icon, UserIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { SIDEBAR_VIEWS } from "@/app/shell/views";
import { useShortcutText } from "@/features/keybindings/bindings";
import { useSettings } from "@/features/settings/store";
import { cn } from "@/lib/cn";
import { Button, type ButtonProps, Tooltip } from "@/ui";

export function Rail() {
    const openSettings = useSettings((s) => s.setModalOpen);
    const settingsShortcut = useShortcutText("settings.open");
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const sidebarView = useLayout((s) => s.sidebarView);
    const showView = useLayout((s) => s.showView);

    return (
        <nav className="flex w-12 shrink-0 flex-col items-center gap-1 pt-2 pb-1.5">
            {SIDEBAR_VIEWS.map(({ id, title, icon }) => (
                <Tooltip key={id} side="right" content={title}>
                    <RailButton
                        label={title}
                        icon={icon}
                        active={sidebarOpen && sidebarView === id}
                        onClick={() => showView(id)}
                    />
                </Tooltip>
            ))}
            <Tooltip side="right" content="Settings" shortcut={settingsShortcut}>
                <RailButton label="Settings" icon={GearSixIcon} className="mt-auto" onClick={() => openSettings(true)} />
            </Tooltip>
            <RailButton label="Account" icon={UserIcon} />
        </nav>
    );
}

interface RailButtonProps extends Omit<ButtonProps, "className" | "children"> {
    label: string;
    icon: Icon;
    active?: boolean;
    className?: string;
}

function RailButton({ label, icon: Icon, active, className, ...props }: RailButtonProps) {
    return (
        <Button
            variant="ghost"
            size="icon-xs"
            aria-label={label}
            aria-pressed={active}
            className={cn("size-8 text-muted hover:text-text", active && "bg-raised text-text", className)}
            {...props}
        >
            <Icon className="size-5" weight={active ? "fill" : "regular"} />
        </Button>
    );
}
