import { chordLabels, type Modifiers } from "@/features/keybindings/chord";
import { Kbd } from "@/ui";

interface ShortcutProps {
    chord: Modifiers & { key?: string };
    pendingKey?: boolean;
    className?: string;
}

export function Shortcut({ chord, pendingKey = false, className }: ShortcutProps) {
    return (
        <Kbd.Group className={className}>
            {chordLabels(chord).map((label, i) => (
                <Kbd key={i}>{label}</Kbd>
            ))}
            {pendingKey && <Kbd aria-hidden className="w-5 border-dashed bg-transparent" />}
        </Kbd.Group>
    );
}
