import {
    conflictsOf,
    resetKeybinding,
    useKeybindings,
    type ResolvedKeybinding
} from "@/features/keybindings/bindings";
import { ShortcutButton } from "@/features/keybindings/components/ShortcutButton";
import { useShortcutRecorder, type RecorderHint } from "@/features/keybindings/hooks/useShortcutRecorder";
import { SettingLabel } from "@/features/settings/components/SettingLabel";
import { cn } from "@/lib/cn";

const tones: Record<RecorderHint["tone"], string> = {
    muted: "text-muted",
    warning: "text-warning",
    danger: "text-danger"
};

export function KeybindingRow({ binding }: { binding: ResolvedKeybinding }) {
    const { command, chord, customized, invalid } = binding;
    const recorder = useShortcutRecorder(binding);
    const conflicts = conflictsOf(useKeybindings(), command.id, chord);

    let note: RecorderHint = { tone: "muted", text: command.description };
    if (recorder.hint) note = recorder.hint;
    else if (invalid) note = { tone: "danger", text: `“${invalid}” in settings.json isn't a valid shortcut` };
    else if (conflicts.length > 0) {
        note = { tone: "warning", text: `Also bound to ${conflicts.map((c) => `“${c.title}”`).join(", ")}` };
    }

    return (
        <div className="flex items-center justify-between gap-4 border-b border-border py-3 last:border-b-0">
            <div className="min-w-0">
                <SettingLabel
                    label={command.title}
                    modified={customized}
                    onRevert={() => resetKeybinding(command.id)}
                />
                <p className={cn("mt-0.5 text-sm", tones[note.tone])}>{note.text}</p>
            </div>
            <ShortcutButton binding={binding} recorder={recorder} />
        </div>
    );
}
