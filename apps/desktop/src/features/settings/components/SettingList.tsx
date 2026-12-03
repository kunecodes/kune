import { SettingRow } from "@/features/settings/components/SettingRow";
import type { AnySettingDef } from "@/features/settings/registry";

export function SettingList({ defs }: { defs: AnySettingDef[] }) {
    return (
        <div className="flex flex-col">
            {defs.map((def) => (
                <SettingRow key={`${def.category}.${String(def.key)}`} def={def} />
            ))}
        </div>
    );
}
