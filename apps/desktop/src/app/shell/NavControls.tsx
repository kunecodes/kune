import { ArrowLeftIcon, ArrowRightIcon } from "@phosphor-icons/react";
import { Button } from "@/ui";

export function NavControls() {
    return (
        <div className="flex h-full shrink-0 items-center gap-0.5 pl-2">
            <Button variant="ghost" size="icon-xs" aria-label="Back" disabled className="size-6 text-muted hover:text-text">
                <ArrowLeftIcon />
            </Button>
            <Button variant="ghost" size="icon-xs" aria-label="Forward" disabled className="size-6 text-muted hover:text-text">
                <ArrowRightIcon />
            </Button>
        </div>
    );
}
