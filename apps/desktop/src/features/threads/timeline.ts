import type { ThreadEvent, UserQuestion } from "@kunecodes/shared";

type TextBlock = {
    kind: "prompt" | "text" | "reasoning" | "error" | "status";
    key: number;
    text: string;
};

export type Block =
    | TextBlock
    | {
          kind: "tool";
          key: number;
          id: string;
          name: string;
          input: unknown;
          output?: string;
      }
    | {
          kind: "permission";
          key: number;
          id: string;
          tool: string;
          input: unknown;
          allowed?: boolean;
          open: boolean;
      }
    | {
          kind: "questions";
          key: number;
          id: string;
          questions: UserQuestion[];
          answers?: string[] | null;
          open: boolean;
      };

export type BlockOf<K extends "tool" | "permission" | "questions"> = Extract<
    Block,
    { kind: K }
>;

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
    ) =>
        requests.get(`${kind}:${id}`) as BlockOf<K> | undefined;

    for (const { seq: key, event } of events) {
        if (event.type === "textDelta" || event.type === "reasoningDelta") {
            const kind = event.type === "textDelta" ? "text" : "reasoning";
            if (streaming?.kind === kind) streaming.text += event.text;
            else {
                streaming = { kind, key, text: event.text };
                push(streaming);
            }
            continue;
        }
        streaming = null;

        switch (event.type) {
            case "prompt":
            case "text":
                push({ kind: event.type, key, text: event.text });
                break;
            case "error":
                push({ kind: "error", key, text: event.message });
                break;
            case "toolCall":
                push({
                    kind: "tool",
                    key,
                    id: event.id,
                    name: event.name,
                    input: event.input
                });
                break;
            case "toolResult": {
                const tool = find("tool", event.id);
                if (tool) tool.output = event.output;
                break;
            }
            case "permissionRequest": {
                const request: BlockOf<"permission"> = {
                    kind: "permission",
                    key,
                    id: event.id,
                    tool: event.tool,
                    input: event.input,
                    open: true
                };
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
                if (event.status === "interrupted")
                    push({ kind: "status", key, text: "Stopped" });
                break;
        }
    }
    return blocks;
}
