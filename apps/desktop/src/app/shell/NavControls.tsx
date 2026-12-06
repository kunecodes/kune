import { ArrowLeftIcon, ArrowRightIcon, SidebarSimpleIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { useShortcutText } from "@/features/keybindings/bindings";
import { goBack, goForward, useNavigation } from "@/features/navigation/store";
import { Button, Tooltip } from "@/ui";

export function NavControls() {
    const sidebarOpen = useLayout((s) => s.sidebarOpen);
    const toggleSidebar = useLayout((s) => s.toggleSidebar);
    const sidebarShortcut = useShortcutText("sidebar.toggle");
    const canBack = useNavigation((s) => s.back.length > 0);
    const canForward = useNavigation((s) => s.forward.length > 0);
    const backShortcut = useShortcutText("nav.back");
    const forwardShortcut = useShortcutText("nav.forward");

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
            <Tooltip side="bottom" content="Back" shortcut={backShortcut}>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Back"
                    disabled={!canBack}
                    onClick={goBack}
                    className="size-6 text-muted hover:text-text"
                >
                    <ArrowLeftIcon />
                </Button>
            </Tooltip>
            <Tooltip side="bottom" content="Forward" shortcut={forwardShortcut}>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Forward"
                    disabled={!canForward}
                    onClick={goForward}
                    className="size-6 text-muted hover:text-text"
                >
                    <ArrowRightIcon />
                </Button>
            </Tooltip>
        </div>
    );
}
