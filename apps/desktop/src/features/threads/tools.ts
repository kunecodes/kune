import type { BlockOf } from "@/features/threads/timeline";

export type ToolBlock = BlockOf<"tool">;

export type CallStatus = "running" | "pending" | "done" | "error" | "denied";

export type ToolKind =
    | "read"
    | "edit"
    | "write"
    | "search"
    | "glob"
    | "web"
    | "exec"
    | "agent"
    | "todo"
    | "other";

// Plumbing, or shown elsewhere (questions get their own record).
const HIDDEN = new Set(["ToolSearch", "AskUserQuestion"]);

export const isHidden = (tool: ToolBlock) => HIDDEN.has(tool.name);

export function kindOf(name: string): ToolKind {
    switch (name) {
        case "Read":
        case "NotebookRead":
            return "read";
        case "Edit":
        case "MultiEdit":
        case "NotebookEdit":
            return "edit";
        case "Write":
            return "write";
        case "Grep":
            return "search";
        case "Glob":
        case "LS":
            return "glob";
        case "WebFetch":
        case "WebSearch":
            return "web";
        case "Bash":
            return "exec";
        case "Task":
        case "Agent":
            return "agent";
        case "TodoWrite":
            return "todo";
        default:
            return "other";
    }
}

export const EXPLORE_KINDS: ReadonlySet<ToolKind> = new Set([
    "read",
    "search",
    "glob",
    "web"
]);

function record(input: unknown): Record<string, unknown> {
    return typeof input === "object" && input !== null && !Array.isArray(input)
        ? (input as Record<string, unknown>)
        : {};
}

export function str(input: unknown, key: string): string | undefined {
    const value = record(input)[key];
    return typeof value === "string" ? value : undefined;
}

function num(input: unknown, key: string): number | undefined {
    const value = record(input)[key];
    return typeof value === "number" ? value : undefined;
}

export const singleLine = (text: string) => text.split(/\s+/).filter(Boolean).join(" ");

const slashes = (path: string) => path.replace(/\\/g, "/");

export const baseName = (path: string) => slashes(path).replace(/\/+$/, "").split("/").pop() ?? path;

// `path` relative to `cwd` when it's inside it.
export function shortPath(path: string, cwd: string | undefined): string {
    const p = slashes(path);
    if (!cwd) return p;
    const base = slashes(cwd).replace(/\/+$/, "");
    const insensitive = /^[a-z]:/i.test(base);
    const inside = insensitive
        ? p.toLowerCase().startsWith(`${base.toLowerCase()}/`)
        : p.startsWith(`${base}/`);
    return inside ? p.slice(base.length + 1) : p;
}

export function pathOf(tool: ToolBlock): string | undefined {
    return str(tool.input, "file_path") ?? str(tool.input, "notebook_path");
}

// The lines a partial read covered: `L500–579`.
export function readRange(tool: ToolBlock): string | undefined {
    const offset = num(tool.input, "offset");
    const limit = num(tool.input, "limit");
    if (offset === undefined && limit === undefined) return undefined;
    const from = offset ?? 1;
    return limit !== undefined ? `L${from}–${from + limit - 1}` : `from L${from}`;
}

const splitLines = (text: string) => (text ? text.replace(/\n$/, "").split("\n") : []);

// Lines added and removed between two snippets, by their longest common subsequence.
function lineDiff(before: string, after: string): { added: number; removed: number } {
    const a = splitLines(before);
    const b = splitLines(after);
    if (a.length * b.length > 250_000) return { added: b.length, removed: a.length };
    let prev = new Array<number>(b.length + 1).fill(0);
    for (const line of a) {
        const next = new Array<number>(b.length + 1).fill(0);
        for (let j = 0; j < b.length; j++) {
            next[j + 1] = line === b[j] ? prev[j]! + 1 : Math.max(prev[j + 1]!, next[j]!);
        }
        prev = next;
    }
    const common = prev[b.length]!;
    return { added: b.length - common, removed: a.length - common };
}

const changes = new WeakMap<ToolBlock, { added: number; removed: number }>();

export function changeOf(tool: ToolBlock): { added: number; removed: number } {
    let change = changes.get(tool);
    if (change) return change;
    const input = tool.input;
    if (tool.name === "Write") change = { added: splitLines(str(input, "content") ?? "").length, removed: 0 };
    else if (tool.name === "MultiEdit") {
        const edits = record(input).edits;
        change = { added: 0, removed: 0 };
        for (const edit of Array.isArray(edits) ? edits : []) {
            const d = lineDiff(str(edit, "old_string") ?? "", str(edit, "new_string") ?? "");
            change.added += d.added;
            change.removed += d.removed;
        }
    } else if (tool.name === "NotebookEdit") change = { added: splitLines(str(input, "new_source") ?? "").length, removed: 0 };
    else change = lineDiff(str(input, "old_string") ?? "", str(input, "new_string") ?? "");
    changes.set(tool, change);
    return change;
}

// What Claude tells the agent when the user turns a call down.
const DENIED = [
    /The user did not allow this/,
    /The user declined/,
    /The user doesn't want to proceed/,
    /tool use was rejected/i
];

export function statusOf(tool: ToolBlock, live: boolean): CallStatus {
    const request = tool.permission;
    if (request?.allowed === false) return "denied";
    if (tool.output !== undefined) {
        if (!tool.isError) return "done";
        return DENIED.some((re) => re.test(tool.output!)) ? "denied" : "error";
    }
    if (request?.open && request.allowed === undefined) return "pending";
    return live ? "running" : "done";
}

// Why a call failed, in a word or two; "failed" when its output doesn't say.
export function failureOf(tool: ToolBlock): string {
    const out = tool.output ?? "";
    const exit = /\bexit(?:ed with)? code:?\s*(-?\d+)/i.exec(out);
    if (tool.name === "Bash" && exit) return `exit ${exit[1]}`;
    if (/String to replace not found/i.test(out)) return "no match";
    if (/matches of the string to replace/i.test(out)) return "several matches";
    if (/has not been read yet/i.test(out)) return "not read first";
    if (/does not exist|no such file|ENOENT|cannot find (?:the )?(?:file|path)/i.test(out)) return "not found";
    if (/timed out/i.test(out)) return "timed out";
    if (/permission denied|EACCES|EPERM|access is denied/i.test(out)) return "no permission";
    if (exit) return `exit ${exit[1]}`;
    return "failed";
}

// A search or listing that came back empty.
export function foundNothing(tool: ToolBlock): boolean {
    return !tool.isError && /^No (?:files|matches) found/m.test(tool.output ?? "");
}

const TENSES: Record<string, [running: string, done: string, unrun: string]> = {
    read: ["Reading", "Read", "Read"],
    edit: ["Editing", "Edited", "Edit"],
    write: ["Writing", "Wrote", "Write"],
    search: ["Searching", "Searched", "Search"],
    glob: ["Listing", "Listed", "List"],
    fetch: ["Fetching", "Fetched", "Fetch"],
    websearch: ["Searching web", "Searched web", "Search web"],
    exec: ["Running", "Ran", "Run"],
    todo: ["Updating tasks", "Updated tasks", "Update tasks"],
    skill: ["Loading skill", "Loaded skill", "Load skill"],
    taskOutput: ["Reading task output", "Read task output", "Read task output"],
    taskStop: ["Stopping task", "Stopped task", "Stop task"]
};

// A pending or denied call never ran, so it gets the plain verb.
const tense = (key: string, status: CallStatus) =>
    TENSES[key]![status === "running" ? 0 : status === "pending" || status === "denied" ? 2 : 1];

// A leading `cd <dir> &&` only says where the rest runs.
const LEADING_CD = /^\s*cd\s+(?:"[^"]*"|'[^']*'|[^\s;&|]+)\s*(?:&&|;)\s*/;

export function commandOf(tool: ToolBlock): string {
    const command = str(tool.input, "command") ?? "";
    const rest = command.replace(LEADING_CD, "");
    return rest.trim() ? rest : command;
}

const sentenceCase = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

const toolWords = (tool: string) =>
    singleLine(tool.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/[_-]+/g, " ")).toLowerCase();

// An MCP server's name as people know it: connector and plugin prefixes peeled.
const serverLabel = (server: string) =>
    singleLine(server.replace(/^claude_ai_/, "").replace(/^plugin_[^_]+_/, "").replace(/[_-]+/g, " "))
        .split(" ")
        .map((word) => (word === word.toLowerCase() ? sentenceCase(word) : word))
        .join(" ");

// The input's most telling value: a string under a well-known key, else its first short string.
export function mainArg(input: unknown): string {
    for (const key of ["query", "q", "url", "uri", "path", "file_path", "command", "name", "title", "id"]) {
        const value = str(input, key);
        if (value?.trim()) return value;
    }
    for (const value of Object.values(record(input))) {
        if (typeof value === "string" && value.trim() && value.length <= 200) return value;
    }
    return "";
}

export type LineContent = {
    label: string;
    // The label is the agent's description of a command rather than a verb.
    described?: boolean;
    file?: string;
    detail?: string;
    note?: string;
};

export function lineContent(tool: ToolBlock, status: CallStatus, cwd: string | undefined): LineContent {
    const input = tool.input;
    const kind = kindOf(tool.name);
    switch (kind) {
        case "read":
            return { label: tense("read", status), file: pathOf(tool), note: readRange(tool) };
        case "edit":
        case "write":
            return { label: tense(kind, status), file: pathOf(tool) };
        case "search": {
            const path = str(input, "path");
            const where = path && shortPath(path, cwd);
            const trimmed = (p: string) => slashes(p).replace(/\/+$/, "").toLowerCase();
            const inCwd = !!cwd && !!path && trimmed(path) === trimmed(cwd);
            return {
                label: tense("search", status),
                detail: singleLine(`“${str(input, "pattern") ?? ""}”${where && !inCwd ? ` in ${where}` : ""}`),
                note: foundNothing(tool) ? "no matches" : undefined
            };
        }
        case "glob":
            return {
                label: tense("glob", status),
                detail: str(input, "pattern") ?? shortPath(str(input, "path") ?? "", cwd),
                note: foundNothing(tool) ? "no files" : undefined
            };
        case "web": {
            if (tool.name === "WebSearch") return { label: tense("websearch", status), detail: singleLine(str(input, "query") ?? "") };
            const url = str(input, "url") ?? "";
            let host = url;
            try {
                host = new URL(url).host;
            } catch {
                // Not a full URL; shown as given.
            }
            return { label: tense("fetch", status), detail: host };
        }
        case "exec": {
            const description = str(input, "description")?.trim();
            const command = singleLine(commandOf(tool));
            return description
                ? { label: sentenceCase(singleLine(description)), described: true, detail: command }
                : { label: tense("exec", status), detail: command };
        }
        case "todo": {
            const todos = record(input).todos;
            const list = Array.isArray(todos) ? todos : [];
            const done = list.filter((t) => str(t, "status") === "completed").length;
            return { label: tense("todo", status), note: list.length ? `${done} of ${list.length} done` : undefined };
        }
        default:
            break;
    }
    if (tool.name === "Skill") return { label: tense("skill", status), detail: str(input, "skill") ?? str(input, "command") ?? "" };
    if (tool.name === "BashOutput" || tool.name === "TaskOutput") return { label: tense("taskOutput", status), detail: str(input, "bash_id") ?? str(input, "task_id") ?? "" };
    if (tool.name === "KillShell" || tool.name === "TaskStop") return { label: tense("taskStop", status), detail: str(input, "shell_id") ?? str(input, "task_id") ?? "" };
    const mcp = /^mcp__(.+?)__(.+)$/.exec(tool.name);
    if (mcp) {
        return {
            label: sentenceCase(toolWords(mcp[2]!)),
            detail: singleLine([serverLabel(mcp[1]!), mainArg(input)].filter(Boolean).join(" · "))
        };
    }
    return { label: sentenceCase(toolWords(tool.name)) || "Tool", detail: singleLine(mainArg(input)) };
}

// What a subagent was asked to do.
export function agentTitle(tool: ToolBlock): string {
    return str(tool.input, "description") || str(tool.input, "subagent_type") || "Subagent";
}

// The first line of a subagent's result, as plain text.
export function resultLine(output: string | undefined): string | undefined {
    return output
        ?.split("\n")
        .map((line) => line.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/[`*_#>]/g, "").replace(/^\s*[-+]\s+/, "").trim())
        .find(Boolean);
}
