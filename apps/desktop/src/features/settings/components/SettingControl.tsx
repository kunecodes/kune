import { NumberSetting } from "@/features/settings/components/NumberSetting";
import type { AnySettingDef } from "@/features/settings/registry";
import { useSettings } from "@/features/settings/store";
import { Select, Switch } from "@/ui";

interface SettingControlProps {
    def: AnySettingDef;
    labelId: string;
}

export function SettingControl({ def, labelId }: SettingControlProps) {
    const value = useSettings(
        (s) =>
            (s.settings[def.category] as Record<string, unknown>)[
                def.key as string
            ]
    );
    const update = useSettings((s) => s.update) as (
        category: string,
        key: string,
        value: unknown
    ) => void;
    const set = (next: unknown) =>
        update(def.category, def.key as string, next);
    const { control } = def;

    switch (control.type) {
        case "switch":
            return (
                <Switch
                    checked={value as boolean}
                    onCheckedChange={set}
                    aria-labelledby={labelId}
                />
            );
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
                <Select
                    value={value as string}
                    onValueChange={set}
                    items={control.options}
                >
                    <Select.Trigger className="w-40" aria-labelledby={labelId}>
                        <Select.Value />
                    </Select.Trigger>
                    <Select.Content>
                        {control.options.map((option) => (
                            <Select.Item
                                key={option.value}
                                value={option.value}
                            >
                                {option.label}
                            </Select.Item>
                        ))}
                    </Select.Content>
                </Select>
            );
    }
}
