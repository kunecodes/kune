import type { Block, BlockOf } from "@/features/threads/timeline";
import {
    EXPLORE_KINDS,
    isHidden,
    kindOf,
    statusOf,
    type ToolBlock
} from "@/features/threads/tools";

export type RunKind = "reads" | "edits" | "searches";

// One line in a group of tool calls and thoughts.
export type Line =
    // `tools` holds the same call made again, back to back; the line shows the latest.
    | { kind: "call"; key: number; tools: ToolBlock[] }
    | { kind: "run"; key: number; run: RunKind; tools: ToolBlock[] }
    | { kind: "explored"; key: number; lines: Line[] }
    | { kind: "thought"; key: number; block: BlockOf<"reasoning">; live: boolean };

export type Item =
    | { kind: "lines"; key: number; lines: Line[] }
    | { kind: "agents"; key: number; tools: ToolBlock[] }
    | { kind: "text"; key: number; block: BlockOf<"text"> }
    | { kind: "error"; key: number; block: BlockOf<"error"> }
    | { kind: "questions"; key: number; block: BlockOf<"questions"> }
    | { kind: "permission"; key: number; block: BlockOf<"permission"> };

function runOf(tool: ToolBlock, live: boolean): RunKind | undefined {
    const status = statusOf(tool, live);
    if (status !== "done" && status !== "running") return undefined;
    const kind = kindOf(tool.name);
    if (kind === "read") return "reads";
    if (kind === "edit" || kind === "write") return "edits";
    if (kind === "search" || kind === "glob") return "searches";
    return undefined;
}

const sameCall = (a: ToolBlock, b: ToolBlock) =>
    a.name === b.name &&
    !!a.isError === !!b.isError &&
    JSON.stringify(a.input) === JSON.stringify(b.input);

// Back-to-back reads, edits or searches share a line, as do repeats of one call.
function pushCall(lines: Line[], tool: ToolBlock, live: boolean) {
    const prev = lines.at(-1);
    const run = runOf(tool, live);
    if (run) {
        if (prev?.kind === "run" && prev.run === run) {
            prev.tools.push(tool);
            return;
        }
        if (prev?.kind === "call" && prev.tools.length === 1 && runOf(prev.tools[0]!, live) === run) {
            lines[lines.length - 1] = { kind: "run", key: prev.key, run, tools: [prev.tools[0]!, tool] };
            return;
        }
    }
    if (prev?.kind === "call" && kindOf(tool.name) !== "todo" && sameCall(prev.tools.at(-1)!, tool)) {
        prev.tools.push(tool);
        return;
    }
    lines.push({ kind: "call", key: tool.key, tools: [tool] });
}

function isExplore(line: Line, live: boolean): boolean {
    if (line.kind === "run") return line.run !== "edits";
    if (line.kind !== "call") return false;
    const tool = line.tools.at(-1)!;
    const status = statusOf(tool, live);
    return EXPLORE_KINDS.has(kindOf(tool.name)) && (status === "done" || status === "running");
}

// Two or more read-only lines in a row fold into one "Explored" line.
function withExplored(lines: Line[], live: boolean): Line[] {
    const out: Line[] = [];
    let run: Line[] = [];
    const flush = () => {
        if (run.length >= 2) out.push({ kind: "explored", key: run[0]!.key, lines: run });
        else out.push(...run);
        run = [];
    };
    for (const line of lines) {
        if (isExplore(line, live)) run.push(line);
        else {
            flush();
            out.push(line);
        }
    }
    flush();
    return out;
}

// A turn's parts as the timeline draws them; `live` while the turn runs.
export function toItems(parts: Block[], live: boolean): Item[] {
    const items: Item[] = [];
    let lines: Line[] | null = null;
    const lastKey = parts.at(-1)?.key;

    const flush = () => {
        if (lines?.length) items.push({ kind: "lines", key: lines[0]!.key, lines: withExplored(lines, live) });
        lines = null;
    };
    const addLine = (add: (lines: Line[]) => void) => {
        lines ??= [];
        add(lines);
    };

    for (const block of parts) {
        switch (block.kind) {
            case "reasoning":
                if (!block.text.trim()) break;
                addLine((l) => l.push({ kind: "thought", key: block.key, block, live: live && block.key === lastKey }));
                break;
            case "tool": {
                if (isHidden(block)) break;
                if (kindOf(block.name) === "agent") {
                    flush();
                    const prev = items.at(-1);
                    if (prev?.kind === "agents") prev.tools.push(block);
                    else items.push({ kind: "agents", key: block.key, tools: [block] });
                    break;
                }
                addLine((l) => pushCall(l, block, live));
                break;
            }
            case "permission":
                if (block.linked) break;
                flush();
                items.push({ kind: "permission", key: block.key, block });
                break;
            case "text":
                if (!block.text.trim()) break;
                flush();
                items.push({ kind: "text", key: block.key, block });
                break;
            case "error":
                flush();
                items.push({ kind: "error", key: block.key, block });
                break;
            case "questions":
                flush();
                items.push({ kind: "questions", key: block.key, block });
                break;
        }
    }
    flush();
    return items;
}
