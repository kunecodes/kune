import { NumberSetting } from "@/features/settings/components/NumberSetting";
import type { AnySettingDef } from "@/features/settings/registry";
import { Select, Switch } from "@/ui";

interface SettingControlProps {
    def: AnySettingDef;
    labelId: string;
    value: unknown;
    onChange: (value: unknown) => void;
}

export function SettingControl({ def, labelId, value, onChange: set }: SettingControlProps) {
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
