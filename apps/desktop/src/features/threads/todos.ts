import type { Block } from "@/features/threads/timeline";

export type TodoStatus = "pending" | "inProgress" | "completed";

export type Todo = {
    text: string;
    // What's shown while it's being worked on ("Running the tests").
    activeText: string;
    status: TodoStatus;
};

const STATUSES: Record<string, TodoStatus> = {
    pending: "pending",
    in_progress: "inProgress",
    completed: "completed"
};

// The agent's latest todo list: Claude rewrites the whole list with each TodoWrite call.
export function currentTodos(blocks: Block[]): Todo[] | null {
    const call = blocks.findLast(
        (block) => block.kind === "tool" && block.name === "TodoWrite"
    );
    if (call?.kind !== "tool") return null;

    const raw = (call.input as { todos?: unknown } | null)?.todos;
    if (!Array.isArray(raw)) return null;

    const todos: Todo[] = [];
    for (const item of raw) {
        if (typeof item !== "object" || item === null) continue;
        const { content, activeForm, status } = item as Record<string, unknown>;
        if (typeof content !== "string") continue;
        todos.push({
            text: content,
            activeText: typeof activeForm === "string" ? activeForm : content,
            status: STATUSES[String(status)] ?? "pending"
        });
    }
    return todos.length > 0 ? todos : null;
}
