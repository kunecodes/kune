import type { ModelChoice, Thread, ThreadEvent } from "@kunecodes/shared";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { backend } from "@/lib/backend";

const demo = () => import("@/features/threads/demo");

export const listThreads = () =>
    backend<Thread[]>("threads_list", undefined, () =>
        demo().then((d) => d.demoThreads())
    );

export const createThread = (projectPath: string, harness: string, choice: ModelChoice) =>
    backend<Thread>("threads_create", { projectPath, harness, choice });

export const setThreadChoice = (threadId: string, choice: ModelChoice) =>
    backend<void>("threads_set_choice", { threadId, choice }, () => undefined);

export const pinThread = (threadId: string, pinned: boolean) =>
    backend<void>("threads_pin", { threadId, pinned }, () => undefined);

export const sendPrompt = (threadId: string, prompt: string) =>
    backend<void>("threads_send", { threadId, prompt });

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
