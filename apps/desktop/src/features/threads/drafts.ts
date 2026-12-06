import { create } from "zustand";
import { persist } from "zustand/middleware";

interface DraftsState {
    drafts: Record<string, string>;
}

const useDrafts = create<DraftsState>()(persist((): DraftsState => ({ drafts: {} }), { name: "kune.drafts" }));

export const NEW_THREAD_DRAFT = "new";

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
