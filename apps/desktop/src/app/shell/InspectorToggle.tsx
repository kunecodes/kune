import { SidebarSimpleIcon } from "@phosphor-icons/react";
import { useLayout } from "@/app/shell/store";
import { useShortcutText } from "@/features/keybindings/bindings";
import { cn } from "@/lib/cn";
import { isMac } from "@/lib/platform";
import { Button, Tooltip } from "@/ui";

export function InspectorToggle() {
    const inspectorOpen = useLayout((s) => s.inspectorOpen);
    const toggleInspector = useLayout((s) => s.toggleInspector);
    const shortcut = useShortcutText("inspector.toggle");

    return (
        <div className={cn("flex h-full shrink-0 items-center", isMac ? "pr-2" : "pr-1")}>
            <Tooltip side="bottom" content={inspectorOpen ? "Hide inspector" : "Show inspector"} shortcut={shortcut}>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Toggle inspector"
                    aria-pressed={inspectorOpen}
                    onClick={toggleInspector}
                    className="size-6 text-muted hover:text-text"
                >
                    <SidebarSimpleIcon className="-scale-x-100" weight={inspectorOpen ? "fill" : "regular"} />
                </Button>
            </Tooltip>
        </div>
    );
}
