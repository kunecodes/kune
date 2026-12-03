import { SettingControl } from "@/features/settings/components/SettingControl";
import type { AnySettingDef } from "@/features/settings/registry";

export function SettingRow({ def }: { def: AnySettingDef }) {
    const labelId = `setting-${def.category}-${String(def.key)}`;

    return (
        <div className="flex items-center justify-between gap-4 border-b border-border py-3 last:border-b-0">
            <div className="min-w-0">
                <div id={labelId} className="text-base font-medium text-text">
                    {def.label}
                </div>
                {def.description && (
                    <p className="mt-0.5 text-sm text-muted">
                        {def.description}
                    </p>
                )}
            </div>
            <div className="shrink-0">
                <SettingControl def={def} labelId={labelId} />
            </div>
        </div>
    );
}
