import { type ComponentProps, type KeyboardEvent, type PointerEvent, useEffect, useRef, useState } from "react";
import { cn } from "@/lib/cn";

export type ResizablePanelSide = "left" | "right" | "top" | "bottom";

export interface ResizablePanelProps extends ComponentProps<"div"> {
    side: ResizablePanelSide;
    defaultSize: number;
    minSize: number;
    maxSize: number;
    storageKey?: string;
    onSizeChange?: (size: number) => void;
}

const KEY_STEP = 16;

// Offsets are from the padding box (inside the 1px border), so -4px centers the 7px handle's 1px line on the border.
const SIDES = {
    left: { axis: "x", sign: 1, border: "border-r", handle: "inset-y-0 -right-1 w-1.75" },
    right: { axis: "x", sign: -1, border: "border-l", handle: "inset-y-0 -left-1 w-1.75" },
    top: { axis: "y", sign: 1, border: "border-b", handle: "inset-x-0 -bottom-1 h-1.75" },
    bottom: { axis: "y", sign: -1, border: "border-t", handle: "inset-x-0 -top-1 h-1.75" },
} as const;

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

const storageId = (key: string) => `kune.panel.${key}`;

function readStoredSize(key: string | undefined): number | undefined {
    if (!key) return undefined;
    const value = Number(localStorage.getItem(storageId(key)));
    return Number.isFinite(value) && value > 0 ? value : undefined;
}

export function ResizablePanel({
    side,
    defaultSize,
    minSize,
    maxSize,
    storageKey,
    onSizeChange,
    className,
    style,
    children,
    ...props
}: ResizablePanelProps) {
    const [size, setSize] = useState(() => clamp(readStoredSize(storageKey) ?? defaultSize, minSize, maxSize));
    const [dragging, setDragging] = useState(false);
    const drag = useRef<{ start: number; size: number; max: number } | null>(null);

    useEffect(() => {
        if (storageKey && !dragging) localStorage.setItem(storageId(storageKey), String(size));
    }, [storageKey, size, dragging]);

    const { axis, sign, border, handle } = SIDES[side];
    const horizontal = axis === "x";
    const cursor = horizontal ? "cursor-ew-resize" : "cursor-ns-resize";
    const coord = (e: PointerEvent) => (horizontal ? e.clientX : e.clientY);
    const extent = (el: Element) => el.getBoundingClientRect()[horizontal ? "width" : "height"];

    // Panels flex-shrink toward minSize when space runs out, so the rendered size can be below `size`.
    // Growth is capped by the slack non-panel siblings (e.g. Stage) have above their own min size.
    const measure = (handle: HTMLElement) => {
        const panel = handle.parentElement as HTMLElement;
        const room = Array.from(panel.parentElement?.children ?? []).reduce((sum, el) => {
            if (el === panel || (el as HTMLElement).dataset.slot === "resizable-panel") return sum;
            const min = Number.parseFloat(getComputedStyle(el)[horizontal ? "minWidth" : "minHeight"]);
            return Number.isNaN(min) ? sum : sum + Math.max(0, extent(el) - min);
        }, 0);
        const current = extent(panel);
        return { current, max: Math.max(minSize, Math.min(maxSize, Math.floor(current + room))) };
    };

    const resize = (next: number, max = maxSize) => {
        const clamped = clamp(Math.round(next), minSize, max);
        if (clamped === size) return;
        setSize(clamped);
        onSizeChange?.(clamped);
    };

    const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        const { current, max } = measure(e.currentTarget);
        drag.current = { start: coord(e), size: current, max };
        setDragging(true);
    };

    const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
        if (!drag.current) return;
        resize(drag.current.size + (coord(e) - drag.current.start) * sign, drag.current.max);
    };

    const endDrag = () => {
        drag.current = null;
        setDragging(false);
    };

    const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
        const [back, forward] = horizontal ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
        const { current, max } = measure(e.currentTarget);
        if (e.key === back) resize(current - KEY_STEP * sign, max);
        else if (e.key === forward) resize(current + KEY_STEP * sign, max);
        else if (e.key === "Home") resize(minSize, max);
        else if (e.key === "End") resize(max, max);
        else return;
        e.preventDefault();
    };

    return (
        <div
            data-slot="resizable-panel"
            className={cn("relative border-border", border, className)}
            style={{ ...style, flex: `0 1 ${size}px`, [horizontal ? "minWidth" : "minHeight"]: minSize }}
            {...props}
        >
            {children}
            <div
                role="separator"
                tabIndex={0}
                aria-orientation={horizontal ? "vertical" : "horizontal"}
                aria-valuenow={size}
                aria-valuemin={minSize}
                aria-valuemax={maxSize}
                data-dragging={dragging || undefined}
                onPointerDown={onPointerDown}
                onPointerMove={onPointerMove}
                onLostPointerCapture={endDrag}
                onKeyDown={onKeyDown}
                onDoubleClick={(e) => resize(defaultSize, measure(e.currentTarget).max)}
                className={cn(
                    "group/handle absolute z-10 flex touch-none justify-center outline-none",
                    horizontal ? "flex-row" : "flex-col",
                    handle,
                    cursor,
                )}
            >
                <div
                    className={cn(
                        "bg-transparent transition-colors duration-150",
                        "group-hover/handle:bg-muted/60 group-hover/handle:delay-300",
                        "group-focus-visible/handle:bg-muted group-data-dragging/handle:bg-muted group-data-dragging/handle:delay-0",
                        horizontal ? "h-full w-px" : "h-px w-full",
                    )}
                />
            </div>
            {dragging && <div className={cn("fixed inset-0 z-50", cursor)} />}
        </div>
    );
}
