import { GearSixIcon, UserIcon } from "@phosphor-icons/react";
import { useCommandChord } from "@/features/keybindings/bindings";
import { ShortcutText } from "@/features/keybindings/components/ShortcutText";
import { useSettings } from "@/features/settings/store";
import { Button, Tooltip } from "@/ui";

export function Rail() {
    const openSettings = useSettings((s) => s.setModalOpen);
    const settingsChord = useCommandChord("settings.open");

    return (
        <nav className="flex w-12 shrink-0 flex-col items-center gap-1 pb-1.5">
            <Tooltip
                side="right"
                content={
                    <span className="flex items-center gap-2">
                        Settings
                        {settingsChord && <ShortcutText chord={settingsChord} />}
                    </span>
                }
            >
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
