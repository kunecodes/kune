import { useState } from "react";
import { NumberField } from "@/ui";

interface NumberSettingProps {
    value: number;
    min: number;
    max: number;
    step?: number;
    onCommit: (value: number) => void;
    labelId: string;
}

export function NumberSetting({ value, min, max, step, onCommit, labelId }: NumberSettingProps) {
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
