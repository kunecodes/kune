import {
    CheckCircleIcon,
    CircleIcon,
    ListChecksIcon
} from "@phosphor-icons/react";
import type { Openness } from "@/features/shelf/Shelf";
import { ShelfItem } from "@/features/shelf/ShelfItem";
import type { Todo } from "@/features/threads/todos";
import { cn } from "@/lib/cn";
import { Spinner } from "@/ui";

export function TasksItem({
    todos,
    working,
    openness
}: {
    todos: Todo[];
    working: boolean;
    openness: Openness;
}) {
    const done = todos.filter((todo) => todo.status === "completed").length;
    const current =
        todos.find((todo) => todo.status === "inProgress") ??
        todos.find((todo) => todo.status === "pending");

    return (
        <ShelfItem
            icon={ListChecksIcon}
            label="Tasks"
            summary={
                current
                    ? current.status === "inProgress"
                        ? current.activeText
                        : current.text
                    : "All done"
            }
            meta={`${done}/${todos.length}`}
            openness={openness}
        >
            <ol className="flex max-h-60 flex-col gap-0.5 overflow-y-auto pt-0.5 pr-2.5 pb-2 pl-2.5">
                {todos.map((todo, i) => (
                    <li
                        key={i}
                        className={cn(
                            "flex items-start gap-2 leading-5",
                            todo.status === "inProgress"
                                ? "text-text"
                                : "text-muted"
                        )}
                    >
                        <span className="grid h-5 w-4 shrink-0 place-items-center">
                            {todo.status === "completed" ? (
                                <CheckCircleIcon
                                    className="size-3.5 text-muted/70"
                                    weight="fill"
                                />
                            ) : todo.status === "inProgress" && working ? (
                                <Spinner size="xs" className="text-text" />
                            ) : (
                                <CircleIcon className="size-3.5" />
                            )}
                        </span>
                        <span
                            className={cn(
                                "min-w-0 flex-1 wrap-anywhere",
                                todo.status === "completed" &&
                                    "text-muted/75 line-through decoration-muted/40"
                            )}
                        >
                            {todo.status === "inProgress"
                                ? todo.activeText
                                : todo.text}
                        </span>
                    </li>
                ))}
            </ol>
        </ShelfItem>
    );
}
