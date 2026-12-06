import type { ModelChoice } from "@kunecodes/shared";
import { useState } from "react";
import { Popover } from "@base-ui/react/popover";
import { CheckIcon, LightningIcon } from "@phosphor-icons/react";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { ModelCard, ROW_PITCH, SEARCH_ID, type Side } from "@/features/harnesses/components/ModelCard";
import {
    effortLabel,
    fitChoice,
    loadModels,
    resolveEffort,
    resolveModel,
    useModels
} from "@/features/harnesses/models";
import { cn } from "@/lib/cn";
import { Skeleton } from "@/ui";

const FAST_CHOICES = [
    { id: "on", label: "On" },
    { id: "off", label: "Off" }
] as const;

const triggerClass = cn(
    "inline-flex h-8 min-w-0 cursor-pointer items-center gap-1.5 rounded-full px-2.5",
    "text-md text-muted outline-none transition-colors duration-150 select-none",
    "hover:bg-hover hover:text-text focus-visible:bg-hover focus-visible:text-text",
    "data-popup-open:bg-hover data-popup-open:text-text"
);

export interface ModelPickerProps {
    harness: string;
    value: ModelChoice;
    onChange: (choice: ModelChoice) => void;
}

// Model, reasoning effort and fast mode in one picker. Picking a model keeps the card open so its effort can be set next.
export function ModelPicker({ harness, value, onChange }: ModelPickerProps) {
    const { models, status } = useModels(harness);
    const model = resolveModel(models, value);
    const effort = resolveEffort(model, value);
    const fast = !!model?.fast && value.fast;
    const [side, setSide] = useState<Side | null>(null);

    if (!model) {
        if (status === "failed") {
            return (
                <button type="button" className={triggerClass} onClick={() => void loadModels(harness, true)}>
                    <span data-model-name className="truncate">
                        Models unavailable
                    </span>
                </button>
            );
        }
        return (
            <span role="status" aria-label="Loading models" className="flex h-8 items-center gap-1.5 px-2.5">
                <Skeleton className="size-3.5 rounded-sm" />
                <Skeleton className="h-3 w-20 rounded-sm" />
            </span>
        );
    }

    const change = (next: ModelChoice) => onChange(fitChoice(models, next));

    return (
        <Popover.Root onOpenChange={(open) => !open && setSide(null)}>
            <Popover.Trigger aria-label={`Model: ${model.name}`} className={triggerClass}>
                {fast ? (
                    <LightningIcon weight="fill" aria-label="Fast mode" className="size-3.5 shrink-0" />
                ) : (
                    <HarnessIcon harness={harness} className="size-3.5" />
                )}
                <span data-model-name className="truncate">
                    {model.name}
                </span>
                {effort && (
                    // Yields first under pressure, so the model name truncates last.
                    <span className="min-w-0 shrink-1000 truncate text-muted/75">{effortLabel(effort)}</span>
                )}
            </Popover.Trigger>
            <Popover.Portal>
                <Popover.Positioner
                    side="top"
                    align="end"
                    sideOffset={10}
                    // The extra room on top keeps it off the title bar, the window's drag handle.
                    collisionPadding={{ top: 48, right: 12, bottom: 12, left: 12 }}
                >
                    <Popover.Popup
                        aria-label="Choose a model"
                        initialFocus={() => document.getElementById(SEARCH_ID)}
                        className={cn(
                            "flex w-72 max-w-(--available-width) flex-col overflow-hidden rounded-md border border-border bg-surface p-1 text-text shadow-lg shadow-shadow/40 outline-none",
                            "origin-(--transform-origin) transition-[opacity,scale] duration-150 ease-out",
                            "data-starting-style:scale-95 data-starting-style:opacity-0",
                            "data-ending-style:scale-95 data-ending-style:opacity-0"
                        )}
                    >
                        <ModelCard
                            harness={harness}
                            models={models}
                            model={model}
                            effort={effort}
                            fast={fast}
                            onPick={(picked) => change({ ...value, model: picked.id })}
                            side={side}
                            onToggleSide={(next) => setSide((current) => (current === next ? null : next))}
                        />
                    </Popover.Popup>
                    {/* Siblings of the popup, which clips its overflow; the positioner places them. */}
                    {side === "fast" && model.fast && (
                        <SideCard
                            label="Fast mode"
                            options={FAST_CHOICES}
                            value={fast ? "on" : "off"}
                            // Level with the Fast mode row, one above Reasoning.
                            lift={model.efforts.length > 0}
                            onSelect={(choice) => {
                                change({ ...value, fast: choice === "on" });
                                setSide(null);
                            }}
                        />
                    )}
                    {side === "effort" && model.efforts.length > 0 && (
                        <SideCard
                            label="Reasoning effort"
                            // Highest first, so the list reads the way the effort grows.
                            options={[...model.efforts].reverse().map((id) => ({ id, label: effortLabel(id) }))}
                            value={effort ?? undefined}
                            onSelect={(level) => {
                                change({ ...value, effort: level });
                                setSide(null);
                            }}
                        />
                    )}
                </Popover.Positioner>
            </Popover.Portal>
        </Popover.Root>
    );
}

// A footer row's choices, beside the card's bottom edge and level with the row that opened it.
function SideCard<T extends string>({
    label,
    options,
    value,
    lift = false,
    onSelect
}: {
    label: string;
    options: readonly { id: T; label: string }[];
    value: T | undefined;
    lift?: boolean;
    onSelect: (value: T) => void;
}) {
    return (
        <div
            role="radiogroup"
            aria-label={label}
            style={lift ? { bottom: ROW_PITCH } : undefined}
            className={cn(
                "absolute right-full bottom-0 mr-2 w-44 rounded-md border border-border bg-surface p-1 shadow-lg shadow-shadow/40",
                "transition-opacity duration-150 ease-out starting:opacity-0"
            )}
        >
            {options.map((option) => {
                const checked = option.id === value;
                return (
                    <button
                        key={option.id}
                        type="button"
                        role="radio"
                        aria-checked={checked}
                        onClick={() => onSelect(option.id)}
                        className={cn(
                            "grid h-8 w-full cursor-pointer grid-cols-[1fr_1rem] items-center gap-x-2 rounded-md px-2.5",
                            "text-left text-xs text-text outline-none select-none",
                            "hover:bg-hover focus-visible:bg-hover"
                        )}
                    >
                        <span>{option.label}</span>
                        {checked && <CheckIcon className="size-3" weight="bold" />}
                    </button>
                );
            })}
        </div>
    );
}
