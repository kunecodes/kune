import { GearSixIcon, UserIcon } from "@phosphor-icons/react";
import { useSettings } from "@/features/settings/store";
import { Button } from "@/ui";

export function Rail() {
    const openSettings = useSettings((s) => s.setModalOpen);

    return (
        <nav className="flex w-12 shrink-0 flex-col items-center gap-1 pb-1.5">
            <Button
                variant="ghost"
                size="icon-sm"
                aria-label="Settings"
                onClick={() => openSettings(true)}
                className="mt-auto text-muted hover:text-text"
            >
                <GearSixIcon />
            </Button>
            <Button variant="ghost" size="icon-sm" aria-label="Account" className="text-muted hover:text-text">
                <UserIcon />
            </Button>
        </nav>
    );
}
