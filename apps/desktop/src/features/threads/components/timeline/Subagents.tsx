import { Collapsible } from "@base-ui/react/collapsible";
import { CaretRightIcon, RobotIcon } from "@phosphor-icons/react";
import { type CSSProperties, use } from "react";
import { HarnessIcon } from "@/features/harnesses/components/HarnessIcon";
import { WipBody } from "@/features/threads/components/timeline/bodies";
import { panelClassName } from "@/features/threads/components/timeline/Line";
import { ThreadContext } from "@/features/threads/context";
import { agentTitle, resultLine, type ToolBlock } from "@/features/threads/tools";
import { cn } from "@/lib/cn";
import { formatElapsed, useNow } from "@/lib/time";

type Phase = "running" | "done" | "failed" | "stopped";

const PHASES: Record<Phase, { dot: string; label: string }> = {
    running: { dot: "bg-info", label: "Running" },
    done: { dot: "bg-success", label: "Completed" },
    failed: { dot: "bg-danger", label: "Failed" },
    stopped: { dot: "bg-muted/60", label: "Stopped" }
};

// What matters most first: the order of a pile, and whose words its row shows.
const URGENCY: Phase[] = ["running", "failed", "stopped", "done"];

function phaseOf(tool: ToolBlock, live: boolean): Phase {
    if (tool.output === undefined) return live ? "running" : "stopped";
    return tool.isError ? "failed" : "done";
}

// Cuts an avatar or its dot out of what's under it, hovered or not.
const cutout = "ring-2 ring-[color:var(--row,var(--color-bg))] transition-shadow";

const rowClassName =
    "flex w-full min-w-0 cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-left outline-none transition-colors [--row:var(--color-bg)] hover:bg-(--row) hover:[--row:color-mix(in_srgb,var(--color-hover)_60%,var(--color-bg))] focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:ring-inset";

function Avatar({ phase }: { phase: Phase }) {
    const { harness } = use(ThreadContext);
    return (
        <span className="relative inline-flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-surface">
            {harness === "claude" ? (
                <HarnessIcon harness="claude" className="size-3.5" />
            ) : (
                <RobotIcon className="size-3.5 text-text" />
            )}
            <span className={cn("absolute -right-px -bottom-px size-2 rounded-full", cutout, PHASES[phase].dot)} />
        </span>
    );
}

function useElapsed(tools: ToolBlock[], live: boolean): number[] {
    const now = useNow(1000, live && tools.some((t) => t.output === undefined));
    return tools.flatMap((t) => {
        if (!t.at) return [];
        const end = t.endedAt ?? (live ? now : undefined);
        return end === undefined ? [] : [Math.max(0, end - t.at)];
    });
}

function SubagentRow({ tool, live }: { tool: ToolBlock; live: boolean }) {
    const phase = phaseOf(tool, live);
    const [elapsed] = useElapsed([tool], live);
    const detail = phase === "running" ? undefined : resultLine(tool.output);
    const running = phase === "running";
    return (
        <Collapsible.Root className="flex flex-col">
            <Collapsible.Trigger className={cn(rowClassName, "group/agent")}>
                <Avatar phase={phase} />
                <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-medium text-text">{agentTitle(tool)}</span>
                    <span className={cn("block truncate text-xs leading-relaxed", phase === "failed" ? "text-danger" : "text-muted")}>
                        <span className={cn(running && "shimmer")}>{detail ?? PHASES[phase].label}</span>
                        {detail && phase !== "done" && ` · ${PHASES[phase].label}`}
                        {elapsed !== undefined && ` · ${formatElapsed(elapsed)}`}
                    </span>
                </span>
                <CaretRightIcon className="size-3.5 shrink-0 text-muted/70 transition-[color,rotate] duration-200 group-hover/agent:text-text group-data-panel-open/agent:rotate-90" />
            </Collapsible.Trigger>
            <Collapsible.Panel className={panelClassName}>
                <div className="pl-11">
                    <WipBody label="Subagent view" />
                </div>
            </Collapsible.Panel>
        </Collapsible.Root>
    );
}

// Avatars a pile shows; past it, the last one's place counts the rest.
const PILE = 4;

function Pile({ phases }: { phases: Phase[] }) {
    const shown = phases.length > PILE ? phases.slice(0, PILE - 1) : phases;
    const rest = phases.length - shown.length;
    return (
        <span aria-hidden className="isolate flex shrink-0">
            {shown.map((phase, i) => (
                <span key={i} className={cn("flex rounded-full", cutout, i > 0 && "-ml-[7px]")} style={{ zIndex: PILE - i }}>
                    <Avatar phase={phase} />
                </span>
            ))}
            {rest > 0 && (
                <span
                    className={cn(
                        "-ml-0.5 inline-flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-surface text-[10px] tracking-tight text-muted tabular",
                        cutout
                    )}
                >
                    +{rest}
                </span>
            )}
        </span>
    );
}

function Stack({ tools, live }: { tools: ToolBlock[]; live: boolean }) {
    const agents = tools.map((tool) => ({ tool, phase: phaseOf(tool, live) }));
    const ranked = [...agents].sort((a, b) => URGENCY.indexOf(a.phase) - URGENCY.indexOf(b.phase));
    const count = (phase: Phase) => agents.filter((a) => a.phase === phase).length;
    const elapsed = useElapsed(tools, live);
    const longest = elapsed.length ? Math.max(...elapsed) : undefined;

    const lead = ranked[0]!;
    const said = lead.phase === "running" ? undefined : resultLine(lead.tool.output);
    const detail =
        count("done") === agents.length
            ? "All completed"
            : `${agentTitle(lead.tool)}: ${said ?? PHASES[lead.phase].label}`;
    const counts = [
        count("running") > 0 && <span key="running" className="shimmer">{count("running")} running</span>,
        count("failed") > 0 && <span key="failed" className="text-danger">{count("failed")} failed</span>,
        count("stopped") > 0 && <span key="stopped">{count("stopped")} stopped</span>,
        count("running") > 0 && count("done") > 0 && <span key="done">{count("done")} done</span>,
        longest !== undefined && <span key="time">{formatElapsed(longest)}</span>
    ].filter(Boolean);

    return (
        <Collapsible.Root className="flex flex-col">
            <Collapsible.Trigger className={cn(rowClassName, "group/stack")}>
                <Pile phases={ranked.map((a) => a.phase)} />
                <span className="min-w-0 flex-1">
                    <span className="flex min-w-0 items-baseline gap-1.5 text-sm">
                        <span className="shrink-0 font-medium text-text">{agents.length} subagents</span>
                        <span className="flex min-w-0 gap-1 truncate text-xs text-muted tabular">
                            {counts.map((c, i) => (
                                <span key={i} className="flex gap-1">
                                    {i > 0 && <span>·</span>}
                                    {c}
                                </span>
                            ))}
                        </span>
                    </span>
                    <span className={cn("block truncate text-xs leading-relaxed", lead.phase === "failed" ? "text-danger" : "text-muted")}>
                        {detail}
                    </span>
                </span>
                <CaretRightIcon className="size-3.5 shrink-0 text-muted/70 transition-[color,rotate] duration-200 group-hover/stack:text-text group-data-panel-open/stack:rotate-90" />
            </Collapsible.Trigger>
            <Collapsible.Panel className={cn(panelClassName, "group/panel")}>
                <div className="ml-[19px] flex flex-col border-l border-border pl-2">
                    {tools.map((tool, i) => (
                        <div
                            key={tool.key}
                            style={{ "--stagger": `${Math.min(i, 8) * 22}ms` } as CSSProperties}
                            className="transition-[opacity,translate] delay-(--stagger) duration-200 ease-out group-data-ending-style/panel:delay-0 group-data-ending-style/panel:opacity-0 group-data-starting-style/panel:-translate-y-1.5 group-data-starting-style/panel:opacity-0 motion-reduce:transition-none"
                        >
                            <SubagentRow tool={tool} live={live} />
                        </div>
                    ))}
                </div>
            </Collapsible.Panel>
        </Collapsible.Root>
    );
}

// Subagents started back to back: one is a row, more fold into a stack.
export function Subagents({ tools, live }: { tools: ToolBlock[]; live: boolean }) {
    return (
        <div className="-mx-2">
            {tools.length > 1 ? <Stack tools={tools} live={live} /> : <SubagentRow tool={tools[0]!} live={live} />}
        </div>
    );
}
