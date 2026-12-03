import { ArrowLeftIcon, ArrowRightIcon, SidebarSimpleIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { useShortcutText } from "@/features/keybindings/bindings";
import { Button, Tooltip } from "@/ui";

export function NavControls() {
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const toggleSidebar = useLayout((s) => s.toggleSidebar);
    const sidebarShortcut = useShortcutText("sidebar.toggle");

    return (
        <div className="flex h-full shrink-0 items-center gap-0.5">
            <div className="flex w-12 shrink-0 justify-center">
                <Tooltip
                    side="bottom"
                    content={sidebarOpen ? "Hide sidebar" : "Show sidebar"}
                    shortcut={sidebarShortcut}
                >
                    <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label="Toggle sidebar"
                        aria-pressed={sidebarOpen}
                        onClick={toggleSidebar}
                        className="size-6 text-muted hover:text-text"
                    >
                        <SidebarSimpleIcon weight={sidebarOpen ? "fill" : "regular"} />
                    </Button>
                </Tooltip>
            </div>
            <Button variant="ghost" size="icon-sm" aria-label="Back" disabled className="size-6 text-muted hover:text-text">
                <ArrowLeftIcon />
            </Button>
            <Button variant="ghost" size="icon-sm" aria-label="Forward" disabled className="size-6 text-muted hover:text-text">
                <ArrowRightIcon />
            </Button>
        </div>
    );
}
