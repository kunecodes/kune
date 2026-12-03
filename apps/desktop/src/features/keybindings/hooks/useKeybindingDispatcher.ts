import { useEffect } from "react";
import { runCommand } from "@/features/commands/registry";
import { currentKeybindings } from "@/features/keybindings/bindings";
import { chordFromEvent, formatChord, isAssignable } from "@/features/keybindings/chord";

function isEditable(target: EventTarget | null) {
    return target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, select") !== null);
}

export function useKeybindingDispatcher() {
    useEffect(() => {
        function onKeyDown(event: KeyboardEvent) {
            if (event.defaultPrevented) return;
            const chord = chordFromEvent(event);
            if (!chord) return;

            const binding = currentKeybindings().byChord.get(formatChord(chord))?.[0];
            if (!binding) return;
            // Hand-edited plain-key shortcuts must not swallow typing.
            if (!isAssignable(chord) && isEditable(event.target)) return;

            event.preventDefault();
            if (event.repeat && !binding.command.repeat) return;
            runCommand(binding.command);
        }

        window.addEventListener("keydown", onKeyDown);
        return () => window.removeEventListener("keydown", onKeyDown);
    }, []);
}
