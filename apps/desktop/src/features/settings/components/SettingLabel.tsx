import { ArrowCounterClockwiseIcon } from "@phosphor-icons/react";
import { Button, Tooltip } from "@/ui";

interface SettingLabelProps {
    id?: string;
    label: string;
    modified: boolean;
    onRevert: () => void;
}

export function SettingLabel({ id, label, modified, onRevert }: SettingLabelProps) {
    return (
        <div className="flex items-center gap-1">
            <div id={id} className="text-base font-medium text-text">
                {label}
            </div>
            {modified && (
                <Tooltip content="Reset to default">
                    <Button
                        variant="ghost"
                        size="icon-xs"
                        aria-label={`Reset ${label} to default`}
                        onClick={onRevert}
                        className="size-5 text-muted hover:text-text"
                    >
                        <ArrowCounterClockwiseIcon className="size-3" />
                    </Button>
                </Tooltip>
            )}
        </div>
    );
}
