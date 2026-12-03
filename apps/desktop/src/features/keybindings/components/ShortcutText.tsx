import { type Chord, chordText } from "@/features/keybindings/chord";
import { cn } from "@/lib/cn";

interface ShortcutTextProps {
    chord: Chord;
    className?: string;
}

export function ShortcutText({ chord, className }: ShortcutTextProps) {
    return <span className={cn("text-muted", className)}>{chordText(chord)}</span>;
}
