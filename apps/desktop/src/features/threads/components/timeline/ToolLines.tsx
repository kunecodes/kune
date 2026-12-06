import {
    BinocularsIcon,
    FileIcon as FileGlyph,
    FilePlusIcon,
    FolderOpenIcon,
    GlobeIcon,
    ListChecksIcon,
    MagnifyingGlassIcon,
    PencilSimpleIcon,
    PuzzlePieceIcon,
    RobotIcon,
    TerminalWindowIcon
} from "@phosphor-icons/react";
import { use, useLayoutEffect, useRef } from "react";
import { ThoughtIcon } from "@/features/threads/components/ThoughtIcon";
import { callBody } from "@/features/threads/components/timeline/bodies";
import {
    CopyAction,
    Counts,
    FileName,
    Fitted,
    Line,
    type LineIcon,
    Note,
    OpenAction,
    softClassName,
    targetClassName
} from "@/features/threads/components/timeline/Line";
import { ThreadContext } from "@/features/threads/context";
import type { Line as LineItem, RunKind } from "@/features/threads/items";
import {
    changeOf,
    commandOf,
    failureOf,
    foundNothing,
    kindOf,
    lineContent,
    pathOf,
    readRange,
    statusOf,
    str,
    type ToolBlock,
    type ToolKind
} from "@/features/threads/tools";
import { isTauri } from "@/lib/platform";
import { formatElapsed, useNow } from "@/lib/time";
import { cn } from "@/lib/cn";

export const ICONS: Record<ToolKind, LineIcon> = {
    read: FileGlyph,
    edit: PencilSimpleIcon,
    write: FilePlusIcon,
    search: MagnifyingGlassIcon,
    glob: FolderOpenIcon,
    web: GlobeIcon,
    exec: TerminalWindowIcon,
    agent: RobotIcon,
    todo: ListChecksIcon,
    other: PuzzlePieceIcon
};

const RUN_ICONS: Record<RunKind, LineIcon> = {
    reads: FileGlyph,
    edits: PencilSimpleIcon,
    searches: MagnifyingGlassIcon
};

// Calls quicker than this don't say how long they took.
const SLOW_MS = 3000;

function LiveDuration({ since }: { since: number }) {
    const ms = useNow() - since;
    return ms >= SLOW_MS ? <Note>{formatElapsed(ms)}</Note> : null;
}

function Duration({ tool, running }: { tool: ToolBlock; running: boolean }) {
    if (!tool.at) return null;
    if (running) return <LiveDuration since={tool.at} />;
    if (!tool.endedAt) return null;
    const ms = tool.endedAt - tool.at;
    return ms >= SLOW_MS ? <Note>{formatElapsed(ms)}</Note> : null;
}

function openLink(url: string) {
    if (isTauri) void import("@tauri-apps/plugin-opener").then(({ openUrl }) => openUrl(url));
    else window.open(url, "_blank", "noopener");
}

function Actions({ tool }: { tool: ToolBlock }) {
    const path = pathOf(tool);
    if (path) return <CopyAction label="Copy path" text={path} />;
    switch (kindOf(tool.name)) {
        case "exec":
            return <CopyAction label="Copy command" text={commandOf(tool)} />;
        case "search":
        case "glob": {
            const pattern = str(tool.input, "pattern");
            return pattern ? <CopyAction label="Copy pattern" text={pattern} /> : null;
        }
        case "web": {
            const url = str(tool.input, "url");
            if (url)
                return (
                    <>
                        <OpenAction label="Open link" onOpen={() => openLink(url)} />
                        <CopyAction label="Copy URL" text={url} />
                    </>
                );
            const query = str(tool.input, "query");
            return query ? <CopyAction label="Copy query" text={query} /> : null;
        }
        default:
            return null;
    }
}

function CallLine({ tools, live }: { tools: ToolBlock[]; live: boolean }) {
    const { cwd } = use(ThreadContext);
    const tool = tools.at(-1)!;
    const status = statusOf(tool, live);
    const running = status === "running";
    const content = lineContent(tool, status, cwd);
    const kind = kindOf(tool.name);
    const change = (kind === "edit" || kind === "write") && status !== "error" ? changeOf(tool) : undefined;

    return (
        <Line
            icon={ICONS[kind]}
            label={content.label}
            described={content.described}
            live={running}
            body={callBody(tool, status, cwd)}
            actions={<Actions tool={tool} />}
        >
            {content.file ? (
                <FileName path={content.file} />
            ) : (
                content.detail && (
                    <span className={cn(targetClassName, content.described && "shrink-[4]")}>{content.detail}</span>
                )
            )}
            {change && <Counts added={change.added} removed={change.removed} />}
            {content.note && <Note>{content.note}</Note>}
            {tools.length > 1 && <Note>×{tools.length}</Note>}
            <Duration tool={tool} running={running} />
            {status === "error" && <Note className="text-danger">{failureOf(tool)}</Note>}
            {status === "denied" && <Note>denied</Note>}
            {status === "pending" && <Note className="text-warning">needs approval</Note>}
        </Line>
    );
}

function RunLine({ run, tools, live }: { run: RunKind; tools: ToolBlock[]; live: boolean }) {
    const running = tools.some((t) => statusOf(t, live) === "running");
    const body = (
        <div className="flex flex-col pb-1">
            {tools.map((tool) => (
                <CallLine key={tool.key} tools={[tool]} live={live} />
            ))}
        </div>
    );

    if (run === "searches") {
        const patterns = [
            ...new Set(
                tools.map((t) => {
                    const pattern = str(t.input, "pattern") ?? "";
                    return kindOf(t.name) === "search" ? `“${pattern}”` : pattern;
                })
            )
        ];
        return (
            <Line icon={RUN_ICONS.searches} label={running ? "Searching" : "Searched"} live={running} body={body}>
                <span className={targetClassName}>{patterns.join(", ")}</span>
                {tools.every(foundNothing) && <Note>no matches</Note>}
            </Line>
        );
    }

    const files = new Map<string, { path: string; range?: string; added: number; removed: number }>();
    for (const tool of tools) {
        const path = pathOf(tool) ?? "";
        const range = run === "reads" ? readRange(tool) : undefined;
        const key = `${path.replace(/\\/g, "/").toLowerCase()}|${range ?? ""}`;
        const entry = files.get(key) ?? { path, range, added: 0, removed: 0 };
        if (run === "edits") {
            const change = changeOf(tool);
            entry.added += change.added;
            entry.removed += change.removed;
        }
        files.set(key, entry);
    }
    const writes = tools.every((t) => kindOf(t.name) === "write");
    const label =
        run === "reads"
            ? running ? "Reading" : "Read"
            : writes
              ? running ? "Writing" : "Wrote"
              : running ? "Editing" : "Edited";

    return (
        <Line icon={RUN_ICONS[run]} label={label} live={running} body={body}>
            <Fitted
                entries={[...files].map(([key, entry]) => ({
                    key,
                    node: (
                        <>
                            <FileName path={entry.path} />
                            {entry.range && <Note>{entry.range}</Note>}
                            <Counts added={entry.added} removed={entry.removed} />
                        </>
                    )
                }))}
            />
        </Line>
    );
}

function plural(n: number, one: string, many: string) {
    return `${n} ${n === 1 ? one : many}`;
}

function ExploredLine({ lines, live }: { lines: LineItem[]; live: boolean }) {
    const tools = lines.flatMap((line) => (line.kind === "call" || line.kind === "run" ? line.tools : []));
    const count = (...kinds: ToolKind[]) => tools.filter((t) => kinds.includes(kindOf(t.name))).length;
    const summary = [
        [count("read"), "file", "files"],
        [count("search", "glob"), "search", "searches"],
        [count("web"), "page", "pages"]
    ] as const;
    const running = tools.some((t) => statusOf(t, live) === "running");
    return (
        <Line
            icon={BinocularsIcon}
            label={running ? "Exploring" : "Explored"}
            live={running}
            body={
                <div className="flex flex-col pb-1">
                    <Lines lines={lines} live={live} />
                </div>
            }
        >
            <span className={softClassName}>
                {summary
                    .filter(([n]) => n > 0)
                    .map(([n, one, many]) => plural(n, one, many))
                    .join(", ")}
            </span>
        </Line>
    );
}

// The heading a thought opens with (the latest while live), else its first sentence.
function preview(text: string, live: boolean): string {
    const headings = [...text.matchAll(/^[ \t]*\*\*([^*\r\n]+)\*\*[ \t]*\r?$/gm)].map((m) => m[1]!);
    const heading = live ? headings.at(-1) : headings[0];
    const plain = (heading ?? text).replace(/\*\*|`+/g, "").replace(/\s+/g, " ").trim();
    if (heading !== undefined) return plain;
    const end = /[.?!:]["'”’)]?(?=\s)/.exec(plain);
    return end ? plain.slice(0, end.index + end[0].length) : plain;
}

// How near its end an open thought must be scrolled to keep following as it streams.
const LIVE_EDGE = 24;

function ThoughtBody({ text, live }: { text: string; live: boolean }) {
    const ref = useRef<HTMLDivElement>(null);
    const atEdge = useRef(true);
    useLayoutEffect(() => {
        const el = ref.current;
        if (live && atEdge.current && el) el.scrollTop = el.scrollHeight;
    });
    return (
        <div
            ref={ref}
            onScroll={(e) => {
                const el = e.currentTarget;
                atEdge.current = el.scrollHeight - el.scrollTop - el.clientHeight <= LIVE_EDGE;
            }}
            className="flex max-h-96 flex-col gap-2 overflow-auto pt-1 pb-2 text-base text-text/80"
        >
            {text
                .trim()
                .split(/\n\s*\n/)
                .map((paragraph, i) => (
                    <p key={i} className="whitespace-pre-wrap">
                        {paragraph.split(/\*\*(.+?)\*\*/g).map((part, j) =>
                            j % 2 ? (
                                <b key={j} className="font-semibold text-text">
                                    {part}
                                </b>
                            ) : (
                                part
                            )
                        )}
                    </p>
                ))}
        </div>
    );
}

function ThoughtLine({ text, live }: { text: string; live: boolean }) {
    return (
        <Line icon={ThoughtIcon} label={live ? "Thinking" : "Thought"} live={live} body={<ThoughtBody text={text} live={live} />}>
            <span className={cn(softClassName, "group-data-panel-open/line:hidden")}>{preview(text, live)}</span>
        </Line>
    );
}

export function Lines({ lines, live }: { lines: LineItem[]; live: boolean }) {
    return lines.map((line) => {
        switch (line.kind) {
            case "call":
                return <CallLine key={line.key} tools={line.tools} live={live} />;
            case "run":
                return <RunLine key={line.key} run={line.run} tools={line.tools} live={live} />;
            case "explored":
                return <ExploredLine key={line.key} lines={line.lines} live={live} />;
            case "thought":
                return <ThoughtLine key={line.key} text={line.block.text} live={line.live} />;
        }
    });
}
