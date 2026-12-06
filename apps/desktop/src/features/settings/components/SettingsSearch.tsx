import { MagnifyingGlassIcon } from "@phosphor-icons/react";
import { Input } from "@/ui";

interface SettingsSearchProps {
    value: string;
    onChange: (value: string) => void;
}

export function SettingsSearch({ value, onChange }: SettingsSearchProps) {
    return (
        <label className="-mx-2 -mt-2 flex h-10 cursor-text items-center gap-2 border-b border-border px-4 text-muted">
            <MagnifyingGlassIcon className="size-3.5 shrink-0" />
            <Input
                value={value}
                onChange={(event) => onChange(event.target.value)}
                placeholder="Search settings"
                aria-label="Search settings"
                className="h-full rounded-none border-0 px-0 text-sm"
            />
        </label>
    );
}
