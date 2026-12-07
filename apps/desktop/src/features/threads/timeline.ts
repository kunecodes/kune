import type { Attachment, DoneStatus, ThreadEvent, UserQuestion } from "@kunecodes/shared";

type TextKind = "text" | "reasoning" | "error";

type TextBlock = {
    [K in TextKind]: { kind: K; key: number; at: number; text: string };
}[TextKind];

export type Block =
    | TextBlock
    | { kind: "prompt"; key: number; at: number; text: string; attachments: Attachment[] }
    | {
          kind: "tool";
          key: number;
          at: number;
          id: string;
          name: string;
          input: unknown;
          output?: string;
          isError?: boolean;
          endedAt?: number;
          permission?: BlockOf<"permission">;
      }
    | {
          kind: "permission";
          key: number;
          at: number;
          id: string;
          tool: string;
          input: unknown;
          allowed?: boolean;
          open: boolean;
          // Shown on the line of the call it asked about.
          linked: boolean;
      }
    | {
          kind: "questions";
          key: number;
          at: number;
          id: string;
          questions: UserQuestion[];
          answers?: string[] | null;
          open: boolean;
      }
    | { kind: "done"; key: number; at: number; status: DoneStatus };

export type BlockOf<K extends Block["kind"]> = Extract<Block, { kind: K }>;

const sameCall = (tool: BlockOf<"tool">, request: BlockOf<"permission">) =>
    tool.name === request.tool &&
    JSON.stringify(tool.input) === JSON.stringify(request.input);

// Folds a thread's events into what the timeline shows: deltas merge into one block,
// and results and answers attach to the block that asked for them. A request stays open
// until it's answered or its turn ends; the agent can't take an answer after that.
export function toBlocks(events: ThreadEvent[]): Block[] {
    const blocks: Block[] = [];
    const requests = new Map<string, Block>();
    const open = new Set<BlockOf<"permission" | "questions">>();
    let streaming = null as TextBlock | null;

    const push = (block: Block) => {
        blocks.push(block);
        if ("id" in block) requests.set(`${block.kind}:${block.id}`, block);
    };
    const find = <K extends "tool" | "permission" | "questions">(
        kind: K,
        id: string
    ) => requests.get(`${kind}:${id}`) as BlockOf<K> | undefined;
    const link = (tool: BlockOf<"tool">, request: BlockOf<"permission">) => {
        tool.permission = request;
        request.linked = true;
    };

    for (const { seq: key, at, event } of events) {
        if (event.type === "textDelta" || event.type === "reasoningDelta") {
            const kind = event.type === "textDelta" ? "text" : "reasoning";
            if (streaming?.kind === kind) streaming.text += event.text;
            else {
                const block: TextBlock = { kind, key, at, text: event.text };
                streaming = block;
                push(block);
            }
            continue;
        }
        streaming = null;

        switch (event.type) {
            case "prompt":
                push({
                    kind: "prompt",
                    key,
                    at,
                    text: event.text,
                    attachments: event.attachments ?? []
                });
                break;
            case "text":
                push({ kind: "text", key, at, text: event.text });
                break;
            case "error":
                push({ kind: "error", key, at, text: event.message });
                break;
            case "toolCall": {
                const tool: BlockOf<"tool"> = {
                    kind: "tool",
                    key,
                    at,
                    id: event.id,
                    name: event.name,
                    input: event.input
                };
                const request = [...open].find(
                    (r): r is BlockOf<"permission"> =>
                        r.kind === "permission" &&
                        !r.linked &&
                        sameCall(tool, r)
                );
                if (request) link(tool, request);
                push(tool);
                break;
            }
            case "toolResult": {
                const tool = find("tool", event.id);
                if (tool) {
                    tool.output = event.output;
                    tool.isError = event.isError;
                    tool.endedAt = at;
                }
                break;
            }
            case "permissionRequest": {
                const request: BlockOf<"permission"> = {
                    kind: "permission",
                    key,
                    at,
                    id: event.id,
                    tool: event.tool,
                    input: event.input,
                    open: true,
                    linked: false
                };
                const tool = blocks.findLast(
                    (b): b is BlockOf<"tool"> =>
                        b.kind === "tool" &&
                        b.output === undefined &&
                        !b.permission &&
                        sameCall(b, request)
                );
                if (tool) link(tool, request);
                push(request);
                open.add(request);
                break;
            }
            case "permissionResolved": {
                const request = find("permission", event.id);
                if (request) {
                    request.allowed = event.allowed;
                    request.open = false;
                    open.delete(request);
                }
                break;
            }
            case "questions": {
                const asked: BlockOf<"questions"> = {
                    kind: "questions",
                    key,
                    at,
                    id: event.id,
                    questions: event.questions,
                    open: true
                };
                push(asked);
                open.add(asked);
                break;
            }
            case "questionsAnswered": {
                const asked = find("questions", event.id);
                if (asked) {
                    asked.answers = event.answers;
                    asked.open = false;
                    open.delete(asked);
                }
                break;
            }
            case "done":
                for (const request of open) request.open = false;
                open.clear();
                push({ kind: "done", key, at, status: event.status });
                break;
        }
    }
    return blocks;
}

export type Turn = {
    key: number;
    prompt?: BlockOf<"prompt">;
    // What the agent did and said, in order.
    parts: Block[];
    done?: BlockOf<"done">;
};

export function toTurns(blocks: Block[]): Turn[] {
    const turns: Turn[] = [];
    for (const block of blocks) {
        if (block.kind === "prompt") {
            turns.push({ key: block.key, prompt: block, parts: [] });
            continue;
        }
        let turn = turns.at(-1);
        if (!turn || turn.done) {
            turn = { key: block.key, parts: [] };
            turns.push(turn);
        }
        if (block.kind === "done") turn.done = block;
        else turn.parts.push(block);
    }
    return turns;
}
