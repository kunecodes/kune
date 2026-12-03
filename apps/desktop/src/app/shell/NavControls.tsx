import { ArrowLeftIcon, ArrowRightIcon, SidebarSimpleIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { useCommandChord } from "@/features/keybindings/bindings";
import { ShortcutText } from "@/features/keybindings/components/ShortcutText";
import { Button, Tooltip } from "@/ui";

export function NavControls() {
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const toggleSidebar = useLayout((s) => s.toggleSidebar);
    const sidebarChord = useCommandChord("sidebar.toggle");

    return (
        <div className="flex h-full shrink-0 items-center gap-0.5 pl-2">
            <Tooltip
                side="bottom"
                content={
                    <span className="flex items-center gap-2">
                        {sidebarOpen ? "Hide sidebar" : "Show sidebar"}
                        {sidebarChord && <ShortcutText chord={sidebarChord} />}
                    </span>
                }
            >
                <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label="Toggle sidebar"
                    aria-pressed={sidebarOpen}
                    onClick={toggleSidebar}
                    className="size-6 text-muted hover:text-text"
                >
                    <SidebarSimpleIcon weight={sidebarOpen ? "fill" : "regular"} />
                </Button>
            </Tooltip>
            <Button variant="ghost" size="icon-xs" aria-label="Back" disabled className="size-6 text-muted hover:text-text">
                <ArrowLeftIcon />
            </Button>
            <Button variant="ghost" size="icon-xs" aria-label="Forward" disabled className="size-6 text-muted hover:text-text">
                <ArrowRightIcon />
            </Button>
        </div>
    );
}
