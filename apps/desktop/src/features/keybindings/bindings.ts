import type { Keybindings } from "@kunecodes/shared";
import { COMMANDS, defaultKeybinding, getCommand, type Command } from "@/features/commands/registry";
import { chordText, formatChord, parseChord, type Chord } from "@/features/keybindings/chord";
import { matchesQuery } from "@/features/settings/search";
import { useSettings } from "@/features/settings/store";

export interface ResolvedKeybinding {
    command: Command;
    chord: Chord | null;
    customized: boolean;
    invalid?: string;
}

export interface KeybindingIndex {
    list: ResolvedKeybinding[];
    byCommand: Map<string, ResolvedKeybinding>;
    byChord: Map<string, ResolvedKeybinding[]>;
}

function resolve(command: Command, overrides: Keybindings): ResolvedKeybinding {
    if (Object.hasOwn(overrides, command.id)) {
        const raw = overrides[command.id];
        const chord = raw === null ? null : parseChord(raw);
        return { command, chord, customized: true, invalid: raw !== null && !chord ? raw : undefined };
    }
    const fallback = defaultKeybinding(command);
    return { command, chord: fallback ? parseChord(fallback) : null, customized: false };
}

let cached: { overrides: Keybindings; index: KeybindingIndex } | undefined;

export function keybindingsFor(overrides: Keybindings): KeybindingIndex {
    if (cached?.overrides === overrides) return cached.index;

    const list = COMMANDS.map((command) => resolve(command, overrides));
    const byChord = new Map<string, ResolvedKeybinding[]>();
    for (const binding of list) {
        if (!binding.chord) continue;
        const key = formatChord(binding.chord);
        byChord.set(key, [...(byChord.get(key) ?? []), binding]);
    }
    const index = { list, byCommand: new Map(list.map((b) => [b.command.id, b])), byChord };

    cached = { overrides, index };
    return index;
}

export function currentKeybindings(): KeybindingIndex {
    return keybindingsFor(useSettings.getState().settings.keybindings);
}

export function useKeybindings(): KeybindingIndex {
    return keybindingsFor(useSettings((s) => s.settings.keybindings));
}

export function useCommandChord(commandId: string): Chord | null {
    return useKeybindings().byCommand.get(commandId)?.chord ?? null;
}

export function useShortcutText(commandId: string): string | null {
    const chord = useCommandChord(commandId);
    return chord && chordText(chord);
}

export function conflictsOf(index: KeybindingIndex, commandId: string, chord: Chord | null): Command[] {
    if (!chord) return [];
    return (index.byChord.get(formatChord(chord)) ?? [])
        .filter((b) => b.command.id !== commandId)
        .map((b) => b.command);
}

function canonicalDefault(command: Command): string | null {
    const fallback = defaultKeybinding(command);
    const chord = fallback ? parseChord(fallback) : null;
    return chord ? formatChord(chord) : null;
}

function setOverride(overrides: Keybindings, commandId: string, value: string | null) {
    const command = getCommand(commandId);
    if (command && canonicalDefault(command) === value) delete overrides[commandId];
    else overrides[commandId] = value;
}

// Assigning a shortcut that's already taken moves it: the other commands lose it.
export function assignKeybinding(commandId: string, chord: Chord | null): void {
    const value = chord ? formatChord(chord) : null;
    const displaced = conflictsOf(currentKeybindings(), commandId, chord);
    useSettings.getState().mutate((draft) => {
        setOverride(draft.keybindings, commandId, value);
        for (const command of displaced) setOverride(draft.keybindings, command.id, null);
    });
}

export function resetKeybinding(commandId: string): void {
    useSettings.getState().mutate((draft) => {
        delete draft.keybindings[commandId];
    });
}

export function filterKeybindings(index: KeybindingIndex, query: string): ResolvedKeybinding[] {
    return index.list.filter(({ command, chord }) =>
        matchesQuery(query, [
            command.title,
            command.description,
            command.category,
            command.id,
            chord && chordText(chord),
            chord && formatChord(chord),
            "keybindings shortcuts hotkeys"
        ])
    );
}
