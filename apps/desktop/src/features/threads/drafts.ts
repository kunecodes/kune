import { create } from "zustand";
import { persist } from "zustand/middleware";

interface DraftsState {
    drafts: Record<string, string>;
    // Paths of the files attached to each draft.
    attachments: Record<string, string[]>;
}

const NO_ATTACHMENTS: string[] = [];

const useDrafts = create<DraftsState>()(
    persist((): DraftsState => ({ drafts: {}, attachments: {} }), { name: "kune.drafts" })
);

export function newThreadDraftKey(tabId: string): string {
    return `new:${tabId}`;
}

export function threadDraftKey(threadId: string): string {
    return `thread:${threadId}`;
}

export function useDraft(key: string): string {
    return useDrafts((s) => s.drafts[key] ?? "");
}

export function setDraft(key: string, text: string): void {
    useDrafts.setState((s) => {
        const { [key]: _, ...rest } = s.drafts;
        return { drafts: text ? { ...rest, [key]: text } : rest };
    });
}

export function useDraftAttachments(key: string): string[] {
    return useDrafts((s) => s.attachments[key] ?? NO_ATTACHMENTS);
}

export function setDraftAttachments(key: string, update: (paths: string[]) => string[]): void {
    useDrafts.setState((s) => {
        const { [key]: current = NO_ATTACHMENTS, ...rest } = s.attachments;
        const next = update(current);
        return { attachments: next.length ? { ...rest, [key]: next } : rest };
    });
}

export function clearDraft(key: string): void {
    setDraft(key, "");
    setDraftAttachments(key, () => []);
}
