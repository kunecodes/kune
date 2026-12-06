import type { PermissionMode } from "@kunecodes/shared";
import { Menu as MenuPrimitive } from "@base-ui/react/menu";
import { CheckIcon } from "@phosphor-icons/react";
import { PERMISSION_MODES, permissionModeInfo } from "@/features/harnesses/permissions";
import { cn } from "@/lib/cn";
import { Menu } from "@/ui";

const triggerClass = cn(
    "inline-flex h-8 min-w-0 cursor-pointer items-center rounded-full px-2.5",
    "text-md text-muted outline-none transition-colors duration-150 select-none",
    "hover:bg-hover hover:text-text focus-visible:bg-hover focus-visible:text-text",
    "data-popup-open:bg-hover data-popup-open:text-text"
);

export interface PermissionPickerProps {
    value: PermissionMode;
    onChange: (mode: PermissionMode) => void;
}

export function PermissionPicker({ value, onChange }: PermissionPickerProps) {
    const current = permissionModeInfo(value);

    return (
        <Menu>
            <Menu.Trigger aria-label={`Permissions: ${current.label}`} className={triggerClass}>
                <span className="truncate">{current.label}</span>
            </Menu.Trigger>
            <Menu.Content
                side="top"
                align="end"
                sideOffset={10}
                // The extra room on top keeps it off the title bar, the window's drag handle.
                collisionPadding={{ top: 48, right: 12, bottom: 12, left: 12 }}
                className="w-44 bg-surface shadow-shadow/40"
            >
                <Menu.RadioGroup value={value} onValueChange={(mode: PermissionMode) => onChange(mode)}>
                    {PERMISSION_MODES.map((mode) => (
                        <MenuPrimitive.RadioItem
                            key={mode.id}
                            value={mode.id}
                            title={mode.description}
                            closeOnClick
                            className={cn(
                                "grid h-8 w-full cursor-pointer grid-cols-[1fr_1rem] items-center gap-x-2 rounded-md px-2.5",
                                "text-left text-xs text-text outline-none select-none data-highlighted:bg-hover"
                            )}
                        >
                            <span className="truncate">{mode.label}</span>
                            <MenuPrimitive.RadioItemIndicator>
                                <CheckIcon className="size-3" weight="bold" />
                            </MenuPrimitive.RadioItemIndicator>
                        </MenuPrimitive.RadioItem>
                    ))}
                </Menu.RadioGroup>
            </Menu.Content>
        </Menu>
    );
}
