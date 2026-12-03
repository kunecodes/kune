import { isMac, platform } from "@/lib/platform";

export type Modifier = "mod" | "ctrl" | "meta" | "alt" | "shift";

export type Modifiers = Record<Modifier, boolean>;

// `mod` is the platform's primary modifier (⌘ on macOS, Ctrl elsewhere), so stored shortcuts stay portable.
// `ctrl` only occurs on macOS and `meta` (Win/Super) only elsewhere; the other one folds into `mod`.
export interface Chord extends Modifiers {
    key: string;
}

export const NO_MODIFIERS: Modifiers = { mod: false, ctrl: false, meta: false, alt: false, shift: false };

const STORAGE_ORDER: Modifier[] = ["mod", "ctrl", "meta", "alt", "shift"];
const STORAGE_NAMES: Record<Modifier, string> = {
    mod: "Mod",
    ctrl: "Ctrl",
    meta: "Meta",
    alt: "Alt",
    shift: "Shift"
};

const MODIFIER_ALIASES: Record<string, Modifier> = {
    mod: "mod",
    cmdorctrl: "mod",
    commandorcontrol: "mod",
    ctrl: isMac ? "ctrl" : "mod",
    control: isMac ? "ctrl" : "mod",
    cmd: isMac ? "mod" : "meta",
    command: isMac ? "mod" : "meta",
    meta: isMac ? "mod" : "meta",
    super: isMac ? "mod" : "meta",
    win: isMac ? "mod" : "meta",
    alt: "alt",
    option: "alt",
    opt: "alt",
    shift: "shift"
};

const CODE_KEYS: Record<string, string> = {
    Comma: ",",
    Period: ".",
    Slash: "/",
    Backslash: "\\",
    Semicolon: ";",
    Quote: "'",
    Backquote: "`",
    BracketLeft: "[",
    BracketRight: "]",
    Minus: "-",
    Equal: "=",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Escape: "Escape",
    Tab: "Tab",
    Space: "Space",
    Backspace: "Backspace",
    Delete: "Delete",
    Insert: "Insert",
    Home: "Home",
    End: "End",
    PageUp: "PageUp",
    PageDown: "PageDown",
    ArrowUp: "Up",
    ArrowDown: "Down",
    ArrowLeft: "Left",
    ArrowRight: "Right"
};

const SYMBOL_KEYS = new Set(Object.values(CODE_KEYS).filter((key) => key.length === 1));

const NAMED_KEYS = new Map<string, string>([
    ...Object.values(CODE_KEYS)
        .filter((key) => key.length > 1)
        .map((key) => [key.toLowerCase(), key] as const),
    ["esc", "Escape"],
    ["return", "Enter"],
    ["del", "Delete"],
    ["ins", "Insert"],
    ["pgup", "PageUp"],
    ["pgdn", "PageDown"],
    ["arrowup", "Up"],
    ["arrowdown", "Down"],
    ["arrowleft", "Left"],
    ["arrowright", "Right"]
]);

const MODIFIER_KEYS = new Set([
    "Control",
    "Shift",
    "Alt",
    "AltGraph",
    "Meta",
    "OS",
    "Super",
    "Hyper",
    "Fn",
    "FnLock",
    "CapsLock",
    "NumLock",
    "ScrollLock"
]);

function normalizeKey(token: string): string | null {
    if (token.length === 1) {
        if (/[a-z0-9]/i.test(token)) return token.toUpperCase();
        return SYMBOL_KEYS.has(token) ? token : null;
    }
    const lower = token.toLowerCase();
    const named = NAMED_KEYS.get(lower);
    if (named) return named;
    const fn = /^f([1-9]|1\d|2[0-4])$/.exec(lower);
    if (fn) return `F${fn[1]}`;
    const numpad = /^numpad(\d)$/.exec(lower);
    if (numpad) return `Numpad${numpad[1]}`;
    return null;
}

function keyFromCode(code: string): string | null {
    if (code in CODE_KEYS) return CODE_KEYS[code];
    const match = /^(?:Key([A-Z])|Digit(\d)|Numpad(\d))$/.exec(code);
    if (match) return match[1] ?? match[2] ?? `Numpad${match[3]}`;
    return normalizeKey(code);
}

export function parseChord(text: string): Chord | null {
    const tokens = text.split("+").map((token) => token.trim());
    const key = normalizeKey(tokens.pop() ?? "");
    if (!key) return null;

    const chord: Chord = { ...NO_MODIFIERS, key };
    for (const token of tokens) {
        const modifier = MODIFIER_ALIASES[token.toLowerCase()];
        if (!modifier) return null;
        chord[modifier] = true;
    }
    return chord;
}

export function formatChord(chord: Chord): string {
    return [...STORAGE_ORDER.filter((m) => chord[m]).map((m) => STORAGE_NAMES[m]), chord.key].join("+");
}

export function eventModifiers(event: KeyboardEvent): Modifiers {
    return isMac
        ? { mod: event.metaKey, ctrl: event.ctrlKey, meta: false, alt: event.altKey, shift: event.shiftKey }
        : { mod: event.ctrlKey, ctrl: false, meta: event.metaKey, alt: event.altKey, shift: event.shiftKey };
}

// Letters and digits follow the keyboard layout; everything else uses the physical key, so Shift and
// Option don't change what was pressed (Shift+1 stays "1", not "!").
export function chordFromEvent(event: KeyboardEvent): Chord | null {
    if (event.isComposing || MODIFIER_KEYS.has(event.key) || event.getModifierState("AltGraph")) return null;
    const key = /^[a-z0-9]$/i.test(event.key) ? event.key.toUpperCase() : keyFromCode(event.code);
    return key ? { ...eventModifiers(event), key } : null;
}

export function sameChord(a: Chord | null, b: Chord | null): boolean {
    return a !== null && b !== null && formatChord(a) === formatChord(b);
}

// Plain keys and Shift+key would fire while typing, so they need a real modifier. Function keys are fine alone.
export function isAssignable(chord: Chord): boolean {
    return chord.mod || chord.ctrl || chord.meta || chord.alt || /^F\d+$/.test(chord.key);
}

export const MODIFIER_HINT = isMac ? "Shortcuts need ⌘, ⌃ or ⌥" : "Shortcuts need Ctrl or Alt";

const DISPLAY_ORDER: Modifier[] = isMac ? ["ctrl", "alt", "shift", "mod"] : ["mod", "meta", "shift", "alt"];

const MODIFIER_LABELS: Record<Modifier, string> = isMac
    ? { mod: "⌘", ctrl: "⌃", meta: "⌘", alt: "⌥", shift: "⇧" }
    : { mod: "Ctrl", ctrl: "Ctrl", meta: platform === "windows" ? "Win" : "Super", alt: "Alt", shift: "Shift" };

const KEY_LABELS: Record<string, string> = {
    Up: "↑",
    Down: "↓",
    Left: "←",
    Right: "→",
    Escape: "Esc",
    PageUp: "PgUp",
    PageDown: "PgDn",
    ...(isMac && { Enter: "↩", Backspace: "⌫", Delete: "⌦", Tab: "⇥" })
};

export function chordLabels(chord: Modifiers & { key?: string }): string[] {
    const labels = DISPLAY_ORDER.filter((m) => chord[m]).map((m) => MODIFIER_LABELS[m]);
    if (chord.key) labels.push(KEY_LABELS[chord.key] ?? chord.key);
    return labels;
}

export function chordText(chord: Chord): string {
    return chordLabels(chord).join(isMac ? "" : "+");
}
