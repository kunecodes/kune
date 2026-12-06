import { Collapsible } from "@base-ui/react/collapsible";
import {
    ArrowSquareOutIcon,
    CaretRightIcon,
    CheckIcon,
    CopyIcon
} from "@phosphor-icons/react";
import {
    type ComponentType,
    type ReactNode,
    useLayoutEffect,
    useRef,
    useState
} from "react";
import { baseName } from "@/features/threads/tools";
import { writeClipboard } from "@/lib/clipboard";
import { cn } from "@/lib/cn";
import { FileIcon } from "@/ui";

export type LineIcon = ComponentType<{ className?: string }>;

export const panelClassName =
    "h-(--collapsible-panel-height) overflow-hidden transition-[height] duration-200 ease-out data-starting-style:h-0 data-ending-style:h-0 motion-reduce:transition-none";

export const lineClassName =
    "group/line flex h-[26px] w-full min-w-0 items-center gap-2 text-left text-base";

export const targetClassName =
    "min-w-0 truncate text-text/90 transition-colors group-hover/line:text-text";

export const softClassName =
    "min-w-0 truncate text-muted transition-colors group-hover/line:text-text/90";

export const noteClassName = "shrink-0 text-sm text-muted tabular";

// A soft box under a line: output, a list, a placeholder.
export const blockClassName =
    "mt-0.5 mb-2 overflow-x-auto rounded-[9px] border border-border/80 bg-surface px-3 py-2";

// The icon, or on a line that opens, a caret in its place on hover and while open.
function Glyph({ icon: Icon, open }: { icon: LineIcon; open?: boolean }) {
    if (open === undefined) return <Icon className="size-3.5 shrink-0 text-muted/70" />;
    return (
        <span className="relative size-3.5 shrink-0">
            <Icon
                className={cn(
                    "size-3.5 text-muted/70 transition-opacity group-hover/line:opacity-0",
                    open && "opacity-0"
                )}
            />
            <CaretRightIcon
                weight="bold"
                className={cn(
                    "absolute inset-0 m-auto size-3 text-muted opacity-0 transition-[opacity,rotate] duration-200 group-hover/line:opacity-100",
                    open && "rotate-90 opacity-100"
                )}
            />
        </span>
    );
}

export interface LineProps {
    icon: LineIcon;
    label: string;
    // Quiet as a verb, but cut short before its target is.
    described?: boolean;
    live?: boolean;
    children?: ReactNode;
    body?: ReactNode;
    actions?: ReactNode;
}

// A small muted icon, a quiet verb, then what it acted on; a click opens `body` under it.
export function Line({ icon, label, described, live, children, body, actions }: LineProps) {
    const [open, setOpen] = useState(false);
    const words = (
        <>
            <Glyph icon={icon} open={body ? open : undefined} />
            <span
                className={cn(
                    described ? "min-w-[3ch] shrink truncate text-muted" : "shrink-0 text-muted",
                    live && "shimmer"
                )}
            >
                {label}
            </span>
            {children}
        </>
    );
    const row = (trigger: ReactNode) => (
        <div className="group/row relative">
            {trigger}
            {actions && (
                <div className="pointer-events-none absolute inset-y-0 right-0 flex h-[26px] items-center gap-0.5 bg-linear-to-l from-bg from-60% to-transparent pl-8 opacity-0 transition-opacity group-hover/row:pointer-events-auto group-hover/row:opacity-100 has-focus-visible:pointer-events-auto has-focus-visible:opacity-100">
                    {actions}
                </div>
            )}
        </div>
    );
    if (!body) return row(<div className={lineClassName}>{words}</div>);
    return (
        <Collapsible.Root open={open} onOpenChange={setOpen}>
            {row(
                <Collapsible.Trigger className={cn(lineClassName, "cursor-pointer outline-none")}>
                    {words}
                </Collapsible.Trigger>
            )}
            <Collapsible.Panel className={panelClassName}>
                <div className="pl-[22px]">{body}</div>
            </Collapsible.Panel>
        </Collapsible.Root>
    );
}

export function Note({ children, className }: { children: ReactNode; className?: string }) {
    return <span className={cn(noteClassName, className)}>{children}</span>;
}

export function FileName({ path }: { path: string }) {
    return (
        <span className="flex min-w-0 items-center gap-1.5 text-text/90 transition-colors group-hover/line:text-text">
            <FileIcon path={path} className="size-[13px]" />
            <span className="min-w-0 truncate">{baseName(path)}</span>
        </span>
    );
}

export function Counts({ added, removed }: { added: number; removed: number }) {
    if (!added && !removed) return null;
    return (
        <span className="shrink-0 text-sm tabular">
            {added > 0 && <span className="text-success">+{added}</span>}
            {added > 0 && removed > 0 && " "}
            {removed > 0 && <span className="text-danger">−{removed}</span>}
        </span>
    );
}

// Room kept for the "+N" when not everything fits.
const MORE_ROOM = 40;

// Entries side by side, as many as fit whole, then "+N"; an unseen copy is measured to know how many.
export function Fitted({ entries }: { entries: { key: string; node: ReactNode }[] }) {
    const box = useRef<HTMLSpanElement>(null);
    const mirror = useRef<HTMLSpanElement>(null);
    const [fit, setFit] = useState(entries.length);
    useLayoutEffect(() => {
        const measure = () => {
            const room = box.current?.clientWidth ?? 0;
            const kids = Array.from(mirror.current?.children ?? []) as HTMLElement[];
            const right = (i: number) => kids[i]!.offsetLeft + kids[i]!.offsetWidth;
            let n = kids.length;
            if (n && right(n - 1) > room) {
                n--;
                while (n > 1 && right(n - 1) + MORE_ROOM > room) n--;
            }
            setFit(n);
        };
        measure();
        const observer = new ResizeObserver(measure);
        if (box.current) observer.observe(box.current);
        if (mirror.current) observer.observe(mirror.current);
        return () => observer.disconnect();
    }, [entries.length]);
    const shown = Math.min(fit, entries.length);
    return (
        <span ref={box} className="relative flex min-w-0 flex-1 items-center gap-3 overflow-hidden">
            <span
                ref={mirror}
                aria-hidden
                className="pointer-events-none invisible absolute top-0 left-0 flex w-max items-center gap-3"
            >
                {entries.map(({ key, node }) => (
                    <span key={key} className="flex shrink-0 items-center gap-1.5">
                        {node}
                    </span>
                ))}
            </span>
            {entries.slice(0, shown).map(({ key, node }) => (
                <span key={key} className="flex min-w-0 items-center gap-1.5">
                    {node}
                </span>
            ))}
            {shown < entries.length && <Note>+{entries.length - shown}</Note>}
        </span>
    );
}

function ActionButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
    return (
        <button
            type="button"
            aria-label={label}
            onClick={onClick}
            className="inline-flex size-5 cursor-pointer items-center justify-center rounded-[5px] text-muted outline-none transition-colors hover:bg-hover hover:text-text focus-visible:ring-1 focus-visible:ring-accent"
        >
            {children}
        </button>
    );
}

export function CopyAction({ label, text }: { label: string; text: string }) {
    const [copied, setCopied] = useState(false);
    const copy = () =>
        void writeClipboard(text).then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1200);
        });
    return (
        <ActionButton label={label} onClick={copy}>
            {copied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
        </ActionButton>
    );
}

export function OpenAction({ label, onOpen }: { label: string; onOpen: () => void }) {
    return (
        <ActionButton label={label} onClick={onOpen}>
            <ArrowSquareOutIcon className="size-3.5" />
        </ActionButton>
    );
}
