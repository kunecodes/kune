import type { ResolvedKeybinding } from "@/features/keybindings/bindings";
import { chordText, type Modifiers } from "@/features/keybindings/chord";
import { Shortcut } from "@/features/keybindings/components/Shortcut";
import type { ShortcutRecorder } from "@/features/keybindings/hooks/useShortcutRecorder";
import { cn } from "@/lib/cn";

interface ShortcutButtonProps {
    binding: ResolvedKeybinding;
    recorder: ShortcutRecorder;
}

function anyHeld(held: Modifiers) {
    return Object.values(held).some(Boolean);
}

export function ShortcutButton({ binding, recorder }: ShortcutButtonProps) {
    const { command, chord, invalid } = binding;
    const { buttonRef, recording, pending, held } = recorder;

    let content;
    if (recording) {
        if (pending) content = <Shortcut chord={pending} />;
        else if (anyHeld(held)) content = <Shortcut chord={held} pendingKey />;
        else content = <span className="text-muted">Press keys</span>;
    } else if (chord) {
        content = <Shortcut chord={chord} />;
    } else if (invalid) {
        content = <span className="text-danger">Invalid</span>;
    } else {
        content = <span className="text-muted">Not set</span>;
    }

    return (
        <button
            ref={buttonRef}
            type="button"
            onClick={recording ? undefined : recorder.start}
            onBlur={recorder.stop}
            aria-label={`Shortcut for ${command.title}: ${chord ? chordText(chord) : "not set"}`}
            aria-pressed={recording}
            className={cn(
                "flex h-8 w-36 shrink-0 items-center justify-end gap-2 rounded-md border px-2 text-sm outline-none",
                "transition-[background-color,border-color] duration-150 ease-out",
                recording
                    ? "border-border"
                    : "border-transparent hover:border-border cursor-pointer"
            )}
        >
            {content}
        </button>
    );
}
