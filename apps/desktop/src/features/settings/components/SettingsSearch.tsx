import { MagnifyingGlassIcon } from "@phosphor-icons/react";
import { Input } from "@/ui";

interface SettingsSearchProps {
    value: string;
    onChange: (value: string) => void;
}

export function SettingsSearch({ value, onChange }: SettingsSearchProps) {
    return (
        <Input.Group>
            <Input.Addon>
                <MagnifyingGlassIcon />
            </Input.Addon>
            <Input
                value={value}
                onChange={(event) => onChange(event.target.value)}
                placeholder="Search settings"
                aria-label="Search settings"
                className="text-sm"
            />
        </Input.Group>
    );
}
