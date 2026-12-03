import { SettingControl } from "@/features/settings/components/SettingControl";
import { SettingLabel } from "@/features/settings/components/SettingLabel";
import { useSettingValue } from "@/features/settings/hooks/useSettingValue";
import type { AnySettingDef } from "@/features/settings/registry";

export function SettingRow({ def }: { def: AnySettingDef }) {
    const labelId = `setting-${def.category}-${def.key}`;
    const { value, set, modified, reset } = useSettingValue(def);

    return (
        <div className="flex items-center justify-between gap-4 border-b border-border py-3 last:border-b-0">
            <div className="min-w-0">
                <SettingLabel id={labelId} label={def.label} modified={modified} onRevert={reset} />
                {def.description && (
                    <p className="mt-0.5 text-sm text-muted">
                        {def.description}
                    </p>
                )}
            </div>
            <div className="shrink-0">
                <SettingControl def={def} labelId={labelId} value={value} onChange={set} />
            </div>
        </div>
    );
}
