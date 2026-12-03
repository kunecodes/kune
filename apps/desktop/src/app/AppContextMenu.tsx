import { useEffect, useState, type ReactNode } from "react";
import { getCommand, runCommand } from "@/features/commands/registry";
import { useShortcutText } from "@/features/keybindings/bindings";
import { backend } from "@/lib/backend";
import { readClipboard, writeClipboard } from "@/lib/clipboard";
import { isTauri } from "@/lib/platform";
import { ContextMenu } from "@/ui";

interface Target {
    field: HTMLElement | null;
    text: string;
    editable: boolean;
}

const NOTHING: Target = { field: null, text: "", editable: false };

const canInspect = import.meta.env.DEV && isTauri;

function isTextInput(el: Element): el is HTMLInputElement | HTMLTextAreaElement {
    return (
        el instanceof HTMLTextAreaElement ||
        (el instanceof HTMLInputElement && el.type !== "password" && el.selectionStart !== null)
    );
}

// Right-click focuses the field under the cursor (and blurs one outside it), so focus tells what was clicked.
function readTarget(): Target {
    const active = document.activeElement;
    const selection = window.getSelection()?.toString() ?? "";
    if (active instanceof HTMLElement && isTextInput(active)) {
        return {
            field: active,
            text: active.value.slice(active.selectionStart ?? 0, active.selectionEnd ?? 0),
            editable: !active.readOnly && !active.disabled
        };
    }
    if (active instanceof HTMLElement && active.isContentEditable) {
        return { field: active, text: selection, editable: true };
    }
    return { ...NOTHING, text: selection };
}

// Editors that handle paste themselves (CodeMirror, xterm) cancel the event; plain fields get the text typed in.
async function paste(field: HTMLElement) {
    const text = await readClipboard();
    if (!text) return;
    field.focus();
    const data = new DataTransfer();
    data.setData("text/plain", text);
    const event = new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true });
    if (field.dispatchEvent(event)) document.execCommand("insertText", false, text);
}

function cut(field: HTMLElement) {
    field.focus();
    document.execCommand("cut");
}

function refresh() {
    const command = getCommand("window.refresh");
    if (command) runCommand(command);
}

export function AppContextMenu({ children }: { children: ReactNode }) {
    const [target, setTarget] = useState<Target>(NOTHING);
    const refreshShortcut = useShortcutText("window.refresh");

    // Blocks the webview's own menu outside the React tree too.
    useEffect(() => {
        const block = (event: MouseEvent) => event.preventDefault();
        window.addEventListener("contextmenu", block);
        return () => window.removeEventListener("contextmenu", block);
    }, []);

    const { field, text, editable } = target;
    const canEdit = !!field && editable;

    return (
        <ContextMenu>
            <ContextMenu.Trigger
                className="contents select-auto"
                onContextMenu={(event) => {
                    if (event.target instanceof Element && event.target.closest("[role='menu']")) {
                        event.preventDefault();
                        event.preventBaseUIHandler();
                        return;
                    }
                    setTarget(readTarget());
                }}
            >
                {children}
            </ContextMenu.Trigger>
            <ContextMenu.Content className="min-w-44" finalFocus={() => field ?? true}>
                {canEdit && text && <ContextMenu.Item onClick={() => cut(field)}>Cut</ContextMenu.Item>}
                {text && <ContextMenu.Item onClick={() => void writeClipboard(text)}>Copy</ContextMenu.Item>}
                {canEdit && <ContextMenu.Item onClick={() => void paste(field)}>Paste</ContextMenu.Item>}
                {(text || canEdit) && <ContextMenu.Separator />}
                <ContextMenu.Item onClick={refresh}>
                    Refresh
                    {refreshShortcut && <ContextMenu.Shortcut>{refreshShortcut}</ContextMenu.Shortcut>}
                </ContextMenu.Item>
                {canInspect && (
                    <ContextMenu.Item onClick={() => void backend("devtools_open")}>Inspect</ContextMenu.Item>
                )}
            </ContextMenu.Content>
        </ContextMenu>
    );
}
