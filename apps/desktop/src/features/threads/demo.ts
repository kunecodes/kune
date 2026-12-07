import type { AgentEvent, Thread, ThreadEvent } from "@kunecodes/shared";

// A sample thread for the browser-only dev server (`bun desktop dev:web`), which has no agents.

export const DEMO_THREAD_ID = "demo";

function demoRoot(): string {
    try {
        const stored = JSON.parse(localStorage.getItem("kune.projects") ?? "null");
        const path = stored?.projects?.[0]?.path;
        if (typeof path === "string") return path;
    } catch {
        // No dev projects yet.
    }
    return "/demo";
}

const MINUTE = 60_000;

export function demoThreads(): Thread[] {
    return [
        {
            id: DEMO_THREAD_ID,
            projectPath: demoRoot(),
            harness: "claude",
            title: "Retry fetchJson with backoff",
            createdAt: Date.now() - 20 * MINUTE,
            lastSeq: demoEvents().length,
            lastAt: demoEvents().at(-1)?.at ?? Date.now() - 20 * MINUTE,
            pinned: false,
            archived: false,
            choice: { model: null, effort: null, fast: false },
            permissionMode: "default"
        }
    ];
}

const API = "src/features/threads/api.ts";

const TEST_FAIL = `bun test v1.3.4

src/features/threads/api.test.ts:
✓ sendPrompt posts the prompt [3.10ms]
✓ retries on 503 [512.44ms]
✗ fails fast on 404 [761.02ms]
  error: expect(received).toHaveBeenCalledTimes(expected)
  Expected number of calls: 1
  Received number of calls: 3

 2 pass
 1 fail
Ran 3 tests across 1 file. [2.41s]
Exit code 1`;

export function demoEvents(afterSeq = 0): ThreadEvent[] {
    const root = demoRoot().replace(/\\/g, "/").replace(/\/+$/, "");
    const abs = (path: string) => `${root}/${path}`;
    const events: ThreadEvent[] = [];
    let at = Date.now() - 18 * MINUTE;
    let id = 0;
    const push = (event: AgentEvent, after = 400) => {
        at += after;
        events.push({ threadId: DEMO_THREAD_ID, seq: events.length + 1, at, event });
    };
    const call = (name: string, input: unknown, output?: string, opts: { took?: number; isError?: boolean } = {}) => {
        const callId = `t${++id}`;
        push({ type: "toolCall", id: callId, name, input });
        if (output !== undefined)
            push({ type: "toolResult", id: callId, output, isError: opts.isError ?? false }, opts.took ?? 300);
        return callId;
    };
    const think = (text: string) => {
        for (const chunk of text.match(/[\s\S]{1,40}/g) ?? []) push({ type: "reasoningDelta", text: chunk }, 40);
    };
    const say = (text: string) => push({ type: "text", text });

    push({ type: "prompt", text: "Why do threads sometimes come back as unread after a restart?", attachments: [] }, 0);
    think("**Tracing unread state**\n\nUnread is tracked per thread. If it survives a restart wrongly, either the last-seen marker isn't saved, or it's saved before the final event lands. I should find where lastSeen is written.");
    call("Grep", { pattern: "lastSeen", path: root, output_mode: "content", "-n": true }, [
        `${abs("src/features/threads/store.ts")}:42:    seen: Record<string, number>;`,
        `${abs("src/features/threads/store.ts")}:88:        seen: { ...s.seen, [threadId]: last }`,
        `${abs("src/features/threads/store.ts")}:157:            s.activeId === threadId ? { ...s.seen, [threadId]: last } : s.seen;`,
        `${abs("src/features/threads/store.ts")}:161:            lastSeen,`,
        `${abs("src/features/threads/unread.ts")}:12:export const isUnread = (thread: Thread, lastSeen: number) =>`
    ].join("\n"));
    call("Glob", { pattern: "**/unread*.ts" }, [abs("src/features/threads/unread.ts"), abs("src/features/threads/unread.test.ts")].join("\n"));
    call("Read", { file_path: abs("src/features/threads/store.ts") }, "…");
    call("Read", { file_path: abs("src/features/threads/unread.ts") }, "…");
    call("Read", { file_path: abs("apps/server/src/db.ts"), offset: 120, limit: 61 }, "…");
    push({
        type: "questions",
        id: "q1",
        questions: [
            {
                question: "Does it happen after a normal quit, or only after a crash?",
                header: "When",
                options: [{ label: "Normal quit", description: "" }, { label: "Only after a crash", description: "" }],
                multiSelect: false
            }
        ]
    });
    push({ type: "questionsAnswered", id: "q1", answers: ["Normal quit"] }, 6000);
    say("lastSeen is persisted from the store, but the write is debounced. Checking what's on disk after a quit.");
    call("Bash", { command: "bun run scripts/dump-unread.ts", description: "Dump persisted unread state" }, "thread 3f2c  lastSeen 1204  last event 1207\nthread 9b6a  lastSeen 88    last event 88", { took: 4200 });
    say(
        [
            "## Cause",
            "The **last-seen marker** is written through a 500 ms debounce[^debounce], so quitting right after reading a thread drops the final write. On the next launch the thread's last event is newer than the stored marker, and it shows as unread.",
            "| Thread | `lastSeen` | Last event |\n| --- | ---: | ---: |\n| 3f2c | 1204 | 1207 |\n| 9b6a | 88 | 88 |",
            "## Fix",
            "1. Flush the debounce on `beforeunload`.\n2. Keep the debounce for normal writes.\n   - it still batches rapid selection changes",
            "```ts\n// Flush pending writes before the window goes away.\nconst saveSeen = debounce((seen: Record<string, number>) => persist(\"seen\", seen), 500);\n\nwindow.addEventListener(\"beforeunload\", () => saveSeen.flush());\n```",
            "> Tauri fires `beforeunload` on window close, so this covers quitting from the tray too.",
            "- [x] Found the cause\n- [ ] Make the change",
            "Want me to make that change? See [MDN](https://developer.mozilla.org/en-US/docs/Web/API/Window/beforeunload_event).",
            "[^debounce]: Set in `features/threads/store.ts`, shared with the other UI state writes."
        ].join("\n\n")
    );
    push({ type: "done", status: "completed" }, 600);

    push({ type: "prompt", text: "Yes, do it.", attachments: [] }, 2 * MINUTE);
    call("Edit", { file_path: abs("src/features/threads/store.ts"), old_string: "persist(", new_string: "persist(\n    flushOnUnload," }, "ok");
    call("Bash", { command: "git push origin main" }, " ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to 'github.com:kunecodes/kune.git'\nExit code 1", { isError: true });
    push({ type: "error", message: "Rate limit reached. Usage resets in about a minute." });
    push({ type: "done", status: "failed" });

    push({ type: "prompt", text: "Add retry with backoff to fetchJson, then make sure the tests pass.", attachments: [] }, 3 * MINUTE);
    think("**Planning the retry**\n\nThey want retries on fetchJson. Retrying every error would be wrong: a 4xx won't succeed on a second try, so only network errors and 5xx should retry.\n\n**Timeouts**\n\nA hung request never reaches the retry, so each attempt needs AbortSignal.timeout.");
    call("Grep", { pattern: "fetchJson", path: root, output_mode: "content", "-n": true }, [
        `${abs(API)}:4:async function fetchJson<T>(path: string, init?: RequestInit): Promise<T> {`,
        `${abs(API)}:11:    return fetchJson(\`/threads/\${threadId}/prompt\`, {`,
        `${abs(API)}:18:    return fetchJson(\`/threads/\${threadId}/interrupt\`, {`,
        `${abs(API)}:25:    return fetchJson(\`/threads/\${threadId}/permissions\`, {`,
        `${abs("src/features/projects/api.ts")}:9:    return fetchJson<Project[]>("/projects");`,
        `${abs("src/features/agents/api.ts")}:6:export const listAgents = () => fetchJson<Agent[]>("/agents");`
    ].join("\n"));
    call("Glob", { pattern: "**/*.test.ts" }, ["src/features/threads/api.test.ts", "src/features/threads/timeline.test.ts", "src/features/threads/todos.test.ts"].map(abs).join("\n"));
    call("Read", { file_path: abs(API) }, "…");
    call("Read", { file_path: abs("src/features/threads/api.test.ts") }, "…");
    call("Read", { file_path: abs("src/main.tsx"), offset: 1, limit: 40 }, "…");
    call("Read", { file_path: abs("src/lib/backend.ts") }, "…");
    call("Read", { file_path: abs("package.json") }, "…");
    say("fetchJson has no retry and no timeout. Checking AbortSignal.timeout support, then adding a backoff loop.");
    call("WebFetch", { url: "https://developer.mozilla.org/en-US/docs/Web/API/AbortSignal/timeout_static", prompt: "Is AbortSignal.timeout widely supported?" }, "AbortSignal.timeout() returns an AbortSignal that aborts automatically after the given number of milliseconds, rejecting with a TimeoutError DOMException. It's available in all current browsers and in Bun.", { took: 3400 });
    call("Grep", { pattern: "AbortController", path: abs("src") }, "No files found");
    call("Edit", { file_path: abs(API), old_string: "    const res = await fetch(`${SERVER_URL}${path}`, init);\n    if (!res.ok) throw new Error(`${res.status}`);\n    return res.json() as Promise<T>;", new_string: "    for (let attempt = 0; ; attempt++) {\n        try {\n            const res = await fetch(`${SERVER_URL}${path}`, {\n                ...init,\n                signal: AbortSignal.timeout(10_000)\n            });\n            if (!res.ok) throw new HttpError(res);\n            return (await res.json()) as T;\n        } catch (error) {\n            if (attempt >= 2) throw error;\n            await sleep(250 * 2 ** attempt);\n        }\n    }" }, "ok");
    call("Write", { file_path: abs("src/features/threads/errors.ts"), content: "export class HttpError extends Error {\n    constructor(readonly response: Response) {\n        super(`${response.status} ${response.statusText}`);\n    }\n\n    get status() {\n        return this.response.status;\n    }\n}\n" }, "ok");
    call("Bash", { command: "bun test api", description: "Run the api tests" }, TEST_FAIL, { took: 2400, isError: true });
    think("\"fails fast on 404\" got 3 calls. My catch retries everything, including the HttpError thrown for the 404, so I need to check the status before retrying.");
    say("One test expects a single call on a 404, so only 5xx and network errors should retry. Fixing that, and having a few agents check the other callers meanwhile.");
    call("Task", { description: "Find every caller of fetchJson", prompt: "…", subagent_type: "Explore" }, "3 callers, none pass their own signal.\n\nAll of them go through fetchJson.", { took: 14_000 });
    call("Task", { description: "Check other HTTP clients", prompt: "…", subagent_type: "Explore" });
    call("Task", { description: "Review error handling", prompt: "…", subagent_type: "general-purpose" });
    call("Edit", { file_path: abs(API), old_string: "            if (attempt >= 2) throw error;", new_string: "            const retryable = !(error instanceof HttpError) || error.status >= 500;\n            if (!retryable || attempt >= 2) throw error;" }, "ok");
    call("Bash", { command: "git push --force origin main" });
    push({ type: "permissionRequest", id: "r1", tool: "Bash", input: { command: "git push --force origin main" } });
    return events.filter((event) => event.seq > afterSeq);
}
