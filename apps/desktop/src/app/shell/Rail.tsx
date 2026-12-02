import { UserIcon } from "@phosphor-icons/react";
import { Button } from "@/ui";

export function Rail() {
    return (
        <nav className="flex w-12 shrink-0 flex-col items-center pb-1.5">
            <Button
                variant="ghost"
                size="icon-sm"
                aria-label="Account"
                className="mt-auto text-muted hover:text-text"
            >
                <UserIcon />
            </Button>
        </nav>
    );
}
