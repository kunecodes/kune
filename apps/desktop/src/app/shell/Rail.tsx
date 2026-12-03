import { GearSixIcon, UserIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { SIDEBAR_VIEWS } from "@/app/shell/views";
import { useShortcutText } from "@/features/keybindings/bindings";
import { useSettings } from "@/features/settings/store";
import { cn } from "@/lib/cn";
import { Button, Tooltip } from "@/ui";

export function Rail() {
    const openSettings = useSettings((s) => s.setModalOpen);
    const settingsShortcut = useShortcutText("settings.open");
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const sidebarView = useLayout((s) => s.sidebarView);
    const showView = useLayout((s) => s.showView);

    return (
        <nav className="flex w-12 shrink-0 flex-col items-center gap-1 pb-1.5">
            {SIDEBAR_VIEWS.map(({ id, title, icon: Icon }) => {
                const active = sidebarOpen && sidebarView === id;
                return (
                    <Tooltip key={id} side="right" content={title}>
                        <Button
                            variant="ghost"
                            size="icon-sm"
                            aria-label={title}
                            aria-pressed={active}
                            onClick={() => showView(id)}
                            className={cn("text-muted hover:text-text", active && "bg-raised text-text")}
                        >
                            <Icon weight={active ? "fill" : "regular"} />
                        </Button>
                    </Tooltip>
                );
            })}
            <Tooltip side="right" content="Settings" shortcut={settingsShortcut}>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Settings"
                    onClick={() => openSettings(true)}
                    className="mt-auto text-muted hover:text-text"
                >
                    <GearSixIcon />
                </Button>
            </Tooltip>
            <Button variant="ghost" size="icon-sm" aria-label="Account" className="text-muted hover:text-text">
                <UserIcon />
            </Button>
        </nav>
    );
}
