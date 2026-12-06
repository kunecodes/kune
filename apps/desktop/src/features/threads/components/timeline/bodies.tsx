import { ArrowDownIcon, GlobeIcon, HammerIcon } from "@phosphor-icons/react";
import { type ReactNode, useState } from "react";
import { blockClassName } from "@/features/threads/components/timeline/Line";
import {
    type CallStatus,
    commandOf,
    failureOf,
    foundNothing,
    kindOf,
    shortPath,
    str,
    type ToolBlock
} from "@/features/threads/tools";
import { cn } from "@/lib/cn";
import { formatElapsed } from "@/lib/time";
import { FileIcon } from "@/ui";

// Output past this many lines folds into a "N more lines" row.
const MAX_LINES = 24;

// Matches per file shown before "+N more".
const MAX_MATCHES = 3;

const toneOf = (line: string) =>
    /^\s*(?:✓|√)|^\s*\d+ pass/.test(line)
        ? "text-success/85"
        : /^\s*(?:✗|×)|\berror\b|^\s*\d+ fail|rejected/i.test(line)
          ? "text-danger/85"
          : undefined;

function OutputLines({ text, toned, className }: { text: string; toned?: boolean; className?: string }) {
    const lines = text.replace(/\n+$/, "").split("\n");
    const hidden = Math.max(0, lines.length - MAX_LINES);
    return (
        <div className={className}>
            {lines.slice(0, MAX_LINES).map((line, i) => (
                <div key={i} className={cn("min-h-[18px] whitespace-pre", toned && toneOf(line))}>
                    {line}
                </div>
            ))}
            {hidden > 0 && (
                <div className="pt-0.5 font-sans text-muted/85">
                    {hidden.toLocaleString()} more {hidden === 1 ? "line" : "lines"}
                </div>
            )}
        </div>
    );
}

export function WipBody({ label }: { label: string }) {
    return (
        <div className={cn(blockClassName, "flex items-center gap-2 border-dashed bg-transparent text-muted")}>
            <HammerIcon className="size-3.5 shrink-0" />
            <span>
                <span className="font-medium text-text">{label}</span> is a work in progress
            </span>
        </div>
    );
}

function ExecBody({ tool, status }: { tool: ToolBlock; status: CallStatus }) {
    const output = tool.output?.trim() ? tool.output : "";
    const took =
        tool.endedAt && tool.at ? formatElapsed(tool.endedAt - tool.at) : undefined;
    const failure = status === "error" ? failureOf(tool) : undefined;
    return (
        <div className="mt-0.5 mb-2 overflow-hidden rounded-[9px] border border-border/80 bg-surface">
            <div className="flex flex-col gap-1.5 overflow-x-auto px-3 py-2 font-mono text-sm leading-[18px]">
                <OutputLines text={`$ ${commandOf(tool)}`} className="text-text/80" />
                {output && <OutputLines text={output} toned className="text-muted/85" />}
            </div>
            {status === "pending" ? (
                <div className="flex items-center gap-1.5 border-t border-border/70 px-3 py-1 text-sm text-warning">
                    <ArrowDownIcon className="size-3" />
                    Approve or deny it below
                </div>
            ) : (
                (failure || took) && (
                    <div className="flex gap-2.5 border-t border-border/70 px-3 py-1 text-sm text-muted/70 tabular">
                        {failure && <span className="text-danger">{failure}</span>}
                        {took && <span>{took}</span>}
                    </div>
                )
            )}
        </div>
    );
}

function FlatPath({ path, cwd }: { path: string; cwd: string | undefined }) {
    const short = shortPath(path, cwd);
    const cut = short.lastIndexOf("/");
    return (
        <span className="min-w-0 truncate">
            {cut >= 0 && <span className="text-muted/70">{short.slice(0, cut + 1)}</span>}
            <span className="text-text">{short.slice(cut + 1)}</span>
        </span>
    );
}

type Match = { line: number; text: string };

// A search's output as files with their matching lines (`path:12:text`), else as a list of files.
function parseSearch(output: string): { files: string[] } | { matches: Map<string, Match[]> } | undefined {
    const lines = output
        .split("\n")
        .map((l) => l.replace(/\r$/, ""))
        .filter((l) => l.trim() && l !== "--" && !/^Found \d+ /.test(l) && !/^\(Results are truncated/.test(l));
    if (!lines.length) return undefined;
    const matches = new Map<string, Match[]>();
    let hits = 0;
    for (const line of lines) {
        // Context lines use `-` where match lines use `:`.
        const m = /^(.+?):(\d+):(.*)$/.exec(line) ?? /^(.+?)-(\d+)-(.*)$/.exec(line);
        if (!m) return { files: lines };
        if (line.charAt(m[1]!.length) === ":") hits++;
        const list = matches.get(m[1]!) ?? [];
        list.push({ line: Number(m[2]), text: m[3]! });
        matches.set(m[1]!, list);
    }
    return hits ? { matches } : { files: lines };
}

function highlighter(pattern: string, caseless: boolean): RegExp | undefined {
    try {
        return new RegExp(pattern, caseless ? "gi" : "g");
    } catch {
        return undefined;
    }
}

function Highlighted({ text, re }: { text: string; re?: RegExp }) {
    if (!re) return <>{text}</>;
    const parts: ReactNode[] = [];
    let last = 0;
    for (const m of text.matchAll(re)) {
        if (!m[0]) break;
        parts.push(text.slice(last, m.index));
        parts.push(
            <mark key={m.index} className="rounded-[2px] bg-text/10 font-semibold text-text">
                {m[0]}
            </mark>
        );
        last = m.index + m[0].length;
    }
    parts.push(text.slice(last));
    return <>{parts}</>;
}

function MatchFile({ path, matches, re, cwd }: { path: string; matches: Match[]; re?: RegExp; cwd?: string }) {
    const [all, setAll] = useState(false);
    const shown = all ? matches : matches.slice(0, MAX_MATCHES);
    return (
        <div>
            <div className="flex h-[22px] items-center gap-2 text-sm">
                <FlatPath path={path} cwd={cwd} />
                <span className="ml-auto shrink-0 text-xs text-muted/70 tabular">{matches.length}</span>
            </div>
            {shown.map((m, i) => (
                <div
                    key={i}
                    className="group/match -mx-2 flex items-baseline gap-3 rounded-[5px] px-2 text-sm leading-[22px] text-muted hover:bg-surface"
                >
                    <span className="w-[3ch] shrink-0 text-right font-mono text-xs text-muted/45 tabular">{m.line}</span>
                    <span className="min-w-0 truncate font-mono whitespace-pre transition-colors group-hover/match:text-text">
                        <Highlighted text={m.text.trim()} re={re} />
                    </span>
                </div>
            ))}
            {!all && matches.length > MAX_MATCHES && (
                <button
                    type="button"
                    onClick={() => setAll(true)}
                    className="pl-[calc(3ch+12px)] text-sm leading-[22px] text-muted/80 hover:text-text"
                >
                    +{matches.length - MAX_MATCHES} more
                </button>
            )}
        </div>
    );
}

// Files shown before "N more".
const MAX_FILES = 20;

function FileList({ files, cwd }: { files: string[]; cwd?: string }) {
    const [all, setAll] = useState(false);
    const shown = all ? files : files.slice(0, MAX_FILES);
    return (
        <div className="pt-0.5 pb-2">
            {shown.map((file, i) => (
                <div key={i} className="-mx-2 flex h-[22px] items-center gap-1.5 rounded-[5px] px-2 text-sm hover:bg-surface">
                    <FileIcon path={file} className="size-[13px]" />
                    <FlatPath path={file} cwd={cwd} />
                </div>
            ))}
            {!all && files.length > MAX_FILES && (
                <button type="button" onClick={() => setAll(true)} className="text-sm leading-[22px] text-muted/80 hover:text-text">
                    +{files.length - MAX_FILES} more
                </button>
            )}
        </div>
    );
}

function SearchBody({ tool, cwd }: { tool: ToolBlock; cwd?: string }) {
    const parsed = parseSearch(tool.output ?? "");
    if (!parsed) return null;
    if ("files" in parsed) return <FileList files={parsed.files} cwd={cwd} />;
    const re = highlighter(str(tool.input, "pattern") ?? "", tool.input !== null && (tool.input as Record<string, unknown>)["-i"] === true);
    return (
        <div className="flex flex-col gap-2.5 pt-0.5 pb-2">
            {[...parsed.matches].map(([path, matches]) => (
                <MatchFile key={path} path={path} matches={matches} re={re} cwd={cwd} />
            ))}
        </div>
    );
}

function WebBody({ tool }: { tool: ToolBlock }) {
    const target = str(tool.input, "url") ?? str(tool.input, "query") ?? "";
    return (
        <div className={blockClassName}>
            <div className="mb-1 flex min-w-0 items-center gap-1.5 text-sm text-text/85">
                <GlobeIcon className="size-3.5 shrink-0 text-muted" />
                <span className="min-w-0 truncate">{target}</span>
            </div>
            {tool.output?.trim() && (
                <OutputLines text={tool.output.trim()} className="text-sm leading-[18px] text-muted [&>div]:whitespace-pre-wrap" />
            )}
        </div>
    );
}

function GenericBody({ tool }: { tool: ToolBlock }) {
    const input =
        tool.input && typeof tool.input === "object" && Object.keys(tool.input).length
            ? JSON.stringify(tool.input, null, 2)
            : "";
    const output = tool.output?.trim() ? tool.output : "";
    if (!input && !output) return null;
    return (
        <div className={cn(blockClassName, "flex flex-col gap-1.5 font-mono text-sm leading-[18px]")}>
            {input && <OutputLines text={input} className="text-text/80" />}
            {output && <OutputLines text={output} className={tool.isError ? "text-danger/80" : "text-muted/85"} />}
        </div>
    );
}

const WIP: Partial<Record<ReturnType<typeof kindOf>, string>> = {
    read: "File preview",
    edit: "Diff view",
    write: "Diff view"
};

// What a call opens onto, if anything.
export function callBody(tool: ToolBlock, status: CallStatus, cwd: string | undefined): ReactNode {
    const kind = kindOf(tool.name);
    const wip = WIP[kind];
    if (wip) return <WipBody label={wip} />;
    if (status === "denied") return null;
    switch (kind) {
        case "exec":
            return <ExecBody tool={tool} status={status} />;
        case "search":
        case "glob":
            if (!tool.output || foundNothing(tool)) return null;
            if (tool.isError) return <GenericBody tool={tool} />;
            return <SearchBody tool={tool} cwd={cwd} />;
        case "web":
            return tool.output === undefined ? null : <WebBody tool={tool} />;
        case "todo":
            return null;
        default:
            return <GenericBody tool={tool} />;
    }
}
