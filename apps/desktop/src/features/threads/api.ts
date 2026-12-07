import type { ModelChoice, PermissionMode, Thread, ThreadEvent } from "@kunecodes/shared";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { backend } from "@/lib/backend";

const demo = () => import("@/features/threads/demo");

export const listThreads = () =>
    backend<Thread[]>("threads_list", undefined, () =>
        demo().then((d) => d.demoThreads())
    );

export const createThread = (
    projectPath: string,
    harness: string,
    choice: ModelChoice,
    permissionMode: PermissionMode
) => backend<Thread>("threads_create", { projectPath, harness, choice, permissionMode });

export const setThreadChoice = (threadId: string, choice: ModelChoice) =>
    backend<void>("threads_set_choice", { threadId, choice }, () => undefined);

export const setThreadPermissionMode = (threadId: string, mode: PermissionMode) =>
    backend<void>("threads_set_permission_mode", { threadId, mode }, () => undefined);

export const pinThread = (threadId: string, pinned: boolean) =>
    backend<void>("threads_pin", { threadId, pinned }, () => undefined);

export const renameThread = (threadId: string, title: string) =>
    backend<void>("threads_rename", { threadId, title }, () => undefined);

export const archiveThread = (threadId: string, archived: boolean) =>
    backend<void>("threads_archive", { threadId, archived }, () => undefined);

export const deleteThread = (threadId: string) =>
    backend<void>("threads_delete", { threadId }, () => undefined);

export const sendPrompt = (threadId: string, prompt: string, attachments: string[]) =>
    backend<void>("threads_send", { threadId, prompt, attachments });

// Pasted and dropped files have no path of their own, so they're kept on disk for the agent to read.
export const saveAttachment = async (file: File) =>
    backend<string>("attachments_save", new Uint8Array(await file.arrayBuffer()), undefined, {
        headers: { "x-name": encodeURIComponent(file.name) }
    });

export const attachmentPreview = (path: string) =>
    backend<string | null>("attachments_preview", { path }, () => null);

export const threadHistory = (threadId: string, afterSeq = 0) =>
    backend<ThreadEvent[]>("threads_history", { threadId, afterSeq }, () =>
        demo().then((d) =>
            threadId === d.DEMO_THREAD_ID ? d.demoEvents(afterSeq) : []
        )
    );

export const onThreadEvent = (
    handler: (event: ThreadEvent) => void
): Promise<UnlistenFn> =>
    listen<ThreadEvent>("thread-event", ({ payload }) => handler(payload));

export const interruptThread = (threadId: string) =>
    backend<void>("threads_interrupt", { threadId });

export const answerPermission = (
    threadId: string,
    requestId: string,
    allow: boolean
) =>
    backend<void>("threads_answer_permission", { threadId, requestId, allow });

export const answerQuestions = (
    threadId: string,
    requestId: string,
    answers: string[] | null
) =>
    backend<void>("threads_answer_questions", { threadId, requestId, answers });
