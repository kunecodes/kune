import { DEFAULT_SETTINGS } from "@kunecodes/shared";
import type { AnySettingDef } from "@/features/settings/registry";
import { useSettings } from "@/features/settings/store";

type Values = Record<string, Record<string, unknown>>;

export function useSettingValue(def: AnySettingDef) {
    const value = useSettings((s) => (s.settings as unknown as Values)[def.category]?.[def.key]);
    const mutate = useSettings((s) => s.mutate);
    const fallback = (DEFAULT_SETTINGS as unknown as Values)[def.category]?.[def.key];

    function set(next: unknown) {
        mutate((draft) => {
            (draft as unknown as Values)[def.category][def.key] = next;
        });
    }

    return { value, set, modified: value !== fallback, reset: () => set(fallback) };
}
