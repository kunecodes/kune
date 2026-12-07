import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import { attachmentPreview, saveAttachment } from "@/features/threads/api";
import { isTauri } from "@/lib/platform";

export const baseName = (path: string) => path.slice(path.search(/[^/\\]*$/));

export async function pickAttachments(): Promise<string[]> {
    if (!isTauri) return [];
    const picked = await open({ multiple: true, title: "Attach files" });
    return picked ?? [];
}

export function saveAttachments(files: Iterable<File>): Promise<string[]> {
    return Promise.all(Array.from(files, saveAttachment));
}

const previews = new Map<string, Promise<string | null>>();

function previewOf(path: string): Promise<string | null> {
    let preview = previews.get(path);
    if (!preview) {
        preview = attachmentPreview(path).catch(() => null);
        previews.set(path, preview);
    }
    return preview;
}

// A data URL if the file is an image the agent sees as one and still exists; `null` otherwise.
export function useAttachmentPreview(path: string, image = true): string | null {
    const [preview, setPreview] = useState<{ path: string; url: string | null } | null>(null);
    useEffect(() => {
        if (!image) return;
        let live = true;
        void previewOf(path).then((url) => live && setPreview({ path, url }));
        return () => {
            live = false;
        };
    }, [path, image]);
    return image && preview?.path === path ? preview.url : null;
}
