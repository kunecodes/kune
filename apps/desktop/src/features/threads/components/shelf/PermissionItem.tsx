import {
    FileTextIcon,
    GlobeIcon,
    type Icon,
    MagnifyingGlassIcon,
    PencilSimpleIcon,
    ShieldWarningIcon,
    TerminalWindowIcon
} from "@phosphor-icons/react";
import type { Openness } from "@/features/shelf/Shelf";
import {
    ShelfItem,
    shelfActionsClassName,
    shelfBodyClassName,
    shelfBoxClassName
} from "@/features/shelf/ShelfItem";
import type { BlockOf } from "@/features/threads/timeline";
import { cn } from "@/lib/cn";
import { Button } from "@/ui";

type Described = {
    icon: Icon;
    label: string;
    summary?: string;
    description?: string;
    detail?: string;
};

const str = (value: unknown) => (typeof value === "string" ? value : undefined);

// Stand-in until tools get a shared icon/label helper.
function describe(tool: string, input: unknown): Described {
    const fields = (input ?? {}) as Record<string, unknown>;
    const path = str(fields.file_path) ?? str(fields.notebook_path);

    switch (tool) {
        case "Bash": {
            const command = str(fields.command) ?? "";
            return {
                icon: TerminalWindowIcon,
                label: "Run command",
                summary: command.split("\n")[0],
                description: str(fields.description),
                detail: `$ ${command}`
            };
        }
        case "Edit":
        case "MultiEdit":
        case "NotebookEdit":
            return { icon: PencilSimpleIcon, label: "Edit file", summary: path, detail: path };
        case "Write":
            return { icon: PencilSimpleIcon, label: "Write file", summary: path, detail: path };
        case "Read":
            return { icon: FileTextIcon, label: "Read file", summary: path, detail: path };
        case "WebFetch":
            return {
                icon: GlobeIcon,
                label: "Fetch",
                summary: str(fields.url),
                description: str(fields.prompt),
                detail: str(fields.url)
            };
        case "WebSearch":
            return {
                icon: MagnifyingGlassIcon,
                label: "Search the web",
                summary: str(fields.query),
                detail: str(fields.query)
            };
        default:
            return {
                icon: ShieldWarningIcon,
                label: tool,
                detail:
                    input === undefined || input === null
                        ? undefined
                        : JSON.stringify(input, null, 2)
            };
    }
}

export function PermissionItem({
    block,
    openness,
    onAnswer,
    onAllowSession
}: {
    block: BlockOf<"permission">;
    openness: Openness;
    onAnswer: (allow: boolean) => void;
    onAllowSession?: () => void;
}) {
    const { icon, label, summary, description, detail } = describe(
        block.tool,
        block.input
    );

    return (
        <ShelfItem
            icon={icon}
            label={label}
            summary={summary}
            action="Review"
            openness={openness}
        >
            {(description || detail) && (
                <div className={cn(shelfBodyClassName, "flex flex-col gap-2.5")}>
                    {description && (
                        <p className="leading-5 wrap-anywhere whitespace-pre-wrap text-muted">
                            {description}
                        </p>
                    )}
                    {detail && (
                        <pre
                            className={cn(
                                shelfBoxClassName,
                                "max-h-40 px-3 py-2.5 wrap-anywhere whitespace-pre-wrap"
                            )}
                        >
                            {detail}
                        </pre>
                    )}
                </div>
            )}
            <div className={shelfActionsClassName}>
                <Button
                    variant="ghost"
                    size="xs"
                    className="text-sm"
                    onClick={() => onAnswer(false)}
                >
                    Deny
                </Button>
                {onAllowSession && (
                    <Button
                        variant="secondary"
                        size="xs"
                        className="text-sm"
                        onClick={onAllowSession}
                    >
                        Allow for this session
                    </Button>
                )}
                <Button size="xs" className="text-sm" onClick={() => onAnswer(true)}>
                    Allow
                </Button>
            </div>
        </ShelfItem>
    );
}
