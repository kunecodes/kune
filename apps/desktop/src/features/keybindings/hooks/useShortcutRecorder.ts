import { useCallback, useEffect, useRef, useState } from "react";
import {
    assignKeybinding,
    conflictsOf,
    currentKeybindings,
    type ResolvedKeybinding
} from "@/features/keybindings/bindings";
import {
    MODIFIER_HINT,
    NO_MODIFIERS,
    chordFromEvent,
    eventModifiers,
    isAssignable,
    sameChord,
    type Chord,
    type Modifiers
} from "@/features/keybindings/chord";

export interface RecorderHint {
    tone: "muted" | "warning" | "danger";
    text: string;
}

export interface ShortcutRecorder {
    buttonRef: React.RefObject<HTMLButtonElement | null>;
    recording: boolean;
    pending: Chord | null;
    held: Modifiers;
    hint: RecorderHint | null;
    start: () => void;
    stop: () => void;
}

function hasModifiers(event: KeyboardEvent) {
    return event.ctrlKey || event.metaKey || event.altKey;
}

// Records into a window capture listener so nothing else (dialog Escape, global shortcuts) sees the keys.
// A free, valid shortcut saves right away; a taken one waits for Enter so it isn't stolen by accident.
export function useShortcutRecorder(binding: ResolvedKeybinding): ShortcutRecorder {
    const buttonRef = useRef<HTMLButtonElement>(null);
    const [recording, setRecording] = useState(false);
    const [pending, setPending] = useState<Chord | null>(null);
    const [held, setHeld] = useState<Modifiers>(NO_MODIFIERS);
    const commandId = binding.command.id;

    const stop = useCallback(() => {
        setRecording(false);
        setPending(null);
        setHeld(NO_MODIFIERS);
    }, []);

    const start = useCallback(() => {
        setRecording(true);
        setPending(null);
        setHeld(NO_MODIFIERS);
        buttonRef.current?.focus();
    }, []);

    useEffect(() => {
        if (!recording) return;
        // Listeners outlive stop() until the effect cleans up; key-ups from the saving chord land in that gap.
        let active = true;

        function finish() {
            active = false;
            stop();
        }

        function commit(chord: Chord) {
            if (!sameChord(chord, binding.chord)) assignKeybinding(commandId, chord);
            finish();
        }

        function onKeyDown(event: KeyboardEvent) {
            if (!active || (event.key === "Tab" && !hasModifiers(event))) return;
            event.preventDefault();
            event.stopImmediatePropagation();

            const plain = !hasModifiers(event) && !event.shiftKey;
            if (plain && event.key === "Escape") return finish();
            if (plain && event.key === "Enter") {
                if (pending && isAssignable(pending)) commit(pending);
                return;
            }

            setHeld(eventModifiers(event));
            const chord = chordFromEvent(event);
            if (!chord) return;
            if (isAssignable(chord) && conflictsOf(currentKeybindings(), commandId, chord).length === 0) {
                return commit(chord);
            }
            setPending(chord);
        }

        function onKeyUp(event: KeyboardEvent) {
            if (active) setHeld(eventModifiers(event));
        }

        window.addEventListener("keydown", onKeyDown, true);
        window.addEventListener("keyup", onKeyUp, true);
        return () => {
            window.removeEventListener("keydown", onKeyDown, true);
            window.removeEventListener("keyup", onKeyUp, true);
        };
    }, [recording, pending, binding.chord, commandId, stop]);

    return { buttonRef, recording, pending, held, hint: recording ? hintFor(commandId, pending) : null, start, stop };
}

function hintFor(commandId: string, pending: Chord | null): RecorderHint {
    if (!pending) return { tone: "muted", text: "Press the new shortcut, or Esc to cancel" };
    if (!isAssignable(pending)) return { tone: "danger", text: MODIFIER_HINT };
    const titles = conflictsOf(currentKeybindings(), commandId, pending).map((c) => `“${c.title}”`);
    return { tone: "warning", text: `Used by ${titles.join(", ")}. Press Enter to reassign it` };
}
