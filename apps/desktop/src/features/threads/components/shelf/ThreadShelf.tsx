import { SHELF_PRIORITY, Shelf, type ShelfEntry } from "@/features/shelf/Shelf";
import { PermissionItem } from "@/features/threads/components/shelf/PermissionItem";
import { QuestionsItem } from "@/features/threads/components/shelf/QuestionsItem";
import { TasksItem } from "@/features/threads/components/shelf/TasksItem";
import type { Block } from "@/features/threads/timeline";
import { currentTodos } from "@/features/threads/todos";

export interface ThreadShelfProps {
    blocks: Block[];
    running: boolean;
    onPermission: (requestId: string, allow: boolean) => void;
    onAllowSession?: (requestId: string) => void;
    onQuestions: (requestId: string, answers: string[]) => void;
}

// What a thread has to show above its composer: what the agent waits on first, then its tasks.
export function ThreadShelf({
    blocks,
    running,
    onPermission,
    onAllowSession,
    onQuestions
}: ThreadShelfProps) {
    const entries: ShelfEntry[] = [];

    if (running) {
        for (const block of blocks) {
            if (block.kind === "permission" && block.allowed === undefined) {
                entries.push({
                    id: `permission:${block.id}`,
                    priority: SHELF_PRIORITY.request,
                    urgent: true,
                    render: (openness) => (
                        <PermissionItem
                            block={block}
                            openness={openness}
                            onAnswer={(allow) => onPermission(block.id, allow)}
                            onAllowSession={
                                onAllowSession &&
                                (() => onAllowSession(block.id))
                            }
                        />
                    )
                });
            }
            if (block.kind === "questions" && block.answers === undefined) {
                entries.push({
                    id: `questions:${block.id}`,
                    priority: SHELF_PRIORITY.request,
                    urgent: true,
                    render: (openness) => (
                        <QuestionsItem
                            questions={block.questions}
                            openness={openness}
                            onAnswer={(answers) => onQuestions(block.id, answers)}
                        />
                    )
                });
            }
        }
    }

    const todos = currentTodos(blocks);
    if (todos && (running || todos.some((t) => t.status !== "completed"))) {
        entries.push({
            id: "tasks",
            priority: SHELF_PRIORITY.progress,
            render: (openness) => (
                <TasksItem todos={todos} working={running} openness={openness} />
            )
        });
    }

    return <Shelf entries={entries} />;
}
