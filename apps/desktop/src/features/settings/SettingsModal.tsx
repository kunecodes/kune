import { useEffect, useState } from "react";
import { MagnifyingGlassIcon } from "@phosphor-icons/react";
import type { SettingsCategory } from "@kunecodes/shared";
import { CATEGORIES, SETTINGS, searchSettings, type AnySettingDef } from "@/features/settings/registry";
import { useSettings } from "@/features/settings/store";
import { cn } from "@/lib/cn";
import { isMac } from "@/lib/platform";
import { Input, Modal, NumberField, Select, Switch } from "@/ui";

export function SettingsModal() {
    const open = useSettings((s) => s.modalOpen);
    const setOpen = useSettings((s) => s.setModalOpen);

    useEffect(() => {
        function onKeyDown(event: KeyboardEvent) {
            if (event.key !== "," || !(isMac ? event.metaKey : event.ctrlKey)) return;
            event.preventDefault();
            setOpen(!useSettings.getState().modalOpen);
        }
        window.addEventListener("keydown", onKeyDown);
        return () => window.removeEventListener("keydown", onKeyDown);
    }, [setOpen]);

    return (
        <Modal open={open} onOpenChange={setOpen}>
            <Modal.Content size="xl" className="h-[min(640px,100%)] flex-row gap-0 overflow-hidden p-0">
                <SettingsPanel />
            </Modal.Content>
        </Modal>
    );
}

function SettingsPanel() {
    const [query, setQuery] = useState("");
    const [category, setCategory] = useState<SettingsCategory>("general");

    const searching = query.trim() !== "";
    const results = searchSettings(query);
    const current = CATEGORIES.find((c) => c.id === category)!;

    return (
        <>
            <aside className="flex w-52 shrink-0 flex-col gap-3 border-r border-border bg-bg p-2">
                <Input.Group size="sm">
                    <Input.Addon>
                        <MagnifyingGlassIcon />
                    </Input.Addon>
                    <Input
                        value={query}
                        onChange={(event) => setQuery(event.target.value)}
                        placeholder="Search settings"
                        aria-label="Search settings"
                    />
                </Input.Group>
                <nav className="flex flex-col gap-0.5">
                    {CATEGORIES.map(({ id, label, icon: Icon }) => {
                        const count = results.filter((r) => r.category === id).length;
                        return (
                            <button
                                key={id}
                                type="button"
                                onClick={() => {
                                    setCategory(id);
                                    setQuery("");
                                }}
                                aria-current={!searching && id === category ? "page" : undefined}
                                className={cn(
                                    "flex h-8 cursor-pointer items-center gap-2 rounded-md px-2 text-left text-base text-muted outline-none",
                                    "transition-[color,background-color] duration-150 ease-out",
                                    "hover:bg-raised hover:text-text focus-visible:bg-raised focus-visible:text-text",
                                    "aria-[current=page]:bg-raised aria-[current=page]:text-text",
                                    searching && count === 0 && "opacity-50",
                                )}
                            >
                                <Icon className="size-4 shrink-0" />
                                <span className="flex-1 truncate">{label}</span>
                                {searching && <span className="tabular text-xs">{count}</span>}
                            </button>
                        );
                    })}
                </nav>
            </aside>
            <section className="flex min-w-0 flex-1 flex-col">
                <div className="px-6 pt-5 pb-2 pr-12">
                    <Modal.Title>{searching ? "Search results" : current.label}</Modal.Title>
                </div>
                <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
                    {searching ? (
                        results.length > 0 ? (
                            CATEGORIES.map(({ id, label }) => {
                                const defs = results.filter((r) => r.category === id);
                                if (defs.length === 0) return null;
                                return (
                                    <div key={id} className="pt-3">
                                        <h3 className="text-xs font-medium tracking-wide text-muted uppercase">{label}</h3>
                                        <SettingList defs={defs} />
                                    </div>
                                );
                            })
                        ) : (
                            <p className="py-10 text-center text-muted">No settings match “{query.trim()}”.</p>
                        )
                    ) : (
                        <SettingList defs={SETTINGS.filter((def) => def.category === category)} />
                    )}
                </div>
            </section>
        </>
    );
}

function SettingList({ defs }: { defs: AnySettingDef[] }) {
    return (
        <div className="flex flex-col">
            {defs.map((def) => (
                <SettingRow key={`${def.category}.${String(def.key)}`} def={def} />
            ))}
        </div>
    );
}

function SettingRow({ def }: { def: AnySettingDef }) {
    const labelId = `setting-${def.category}-${String(def.key)}`;

    return (
        <div className="flex items-center justify-between gap-6 border-b border-border py-3.5 last:border-b-0">
            <div className="min-w-0">
                <div id={labelId} className="text-base font-medium text-text">
                    {def.label}
                </div>
                {def.description && <p className="mt-0.5 text-sm text-muted">{def.description}</p>}
            </div>
            <div className="shrink-0">
                <SettingControl def={def} labelId={labelId} />
            </div>
        </div>
    );
}

function SettingControl({ def, labelId }: { def: AnySettingDef; labelId: string }) {
    const value = useSettings((s) => (s.settings[def.category] as Record<string, unknown>)[def.key as string]);
    const update = useSettings((s) => s.update) as (category: string, key: string, value: unknown) => void;
    const set = (next: unknown) => update(def.category, def.key as string, next);
    const { control } = def;

    switch (control.type) {
        case "switch":
            return <Switch checked={value as boolean} onCheckedChange={set} aria-labelledby={labelId} />;
        case "number":
            return (
                <NumberSetting
                    value={value as number}
                    min={control.min}
                    max={control.max}
                    step={control.step}
                    onCommit={set}
                    labelId={labelId}
                />
            );
        case "select":
            return (
                <Select value={value as string} onValueChange={set} items={control.options}>
                    <Select.Trigger className="w-36" aria-labelledby={labelId}>
                        <Select.Value />
                    </Select.Trigger>
                    <Select.Content>
                        {control.options.map((option) => (
                            <Select.Item key={option.value} value={option.value}>
                                {option.label}
                            </Select.Item>
                        ))}
                    </Select.Content>
                </Select>
            );
    }
}

interface NumberSettingProps {
    value: number;
    min: number;
    max: number;
    step?: number;
    onCommit: (value: number) => void;
    labelId: string;
}

function NumberSetting({ value, min, max, step, onCommit, labelId }: NumberSettingProps) {
    const [draft, setDraft] = useState<number | null>(value);
    const [synced, setSynced] = useState(value);
    if (synced !== value) {
        setSynced(value);
        setDraft(value);
    }

    return (
        <NumberField
            value={draft}
            min={min}
            max={max}
            step={step}
            onValueChange={setDraft}
            onValueCommitted={(next) => (next === null ? setDraft(value) : onCommit(next))}
            aria-labelledby={labelId}
            className="w-32"
        />
    );
}
