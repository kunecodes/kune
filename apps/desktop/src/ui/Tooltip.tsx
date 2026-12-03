import { createContext, useContext, type ReactElement, type ReactNode } from "react";
import { Tooltip as TooltipPrimitive } from "@base-ui/react/tooltip";
import { cn } from "@/lib/cn";

interface TriggerOptions {
    delay?: number;
    closeDelay?: number;
    closeOnClick?: boolean;
}

const TriggerContext = createContext<TriggerOptions>({});

export interface TooltipProps
    extends TooltipPrimitive.Root.Props,
        TriggerOptions,
        Pick<TooltipContentProps, "side" | "align" | "sideOffset" | "arrow"> {
    content?: ReactNode;
    shortcut?: string | null;
}

export function Tooltip({
    delay,
    closeDelay,
    closeOnClick,
    content,
    shortcut,
    side,
    align,
    sideOffset,
    arrow,
    children,
    ...props
}: TooltipProps) {
    return (
        <TriggerContext value={{ delay, closeDelay, closeOnClick }}>
            <TooltipPrimitive.Root {...props}>
                {content === undefined ? (
                    children
                ) : (
                    <>
                        <TooltipTrigger render={children as ReactElement} />
                        <TooltipContent side={side} align={align} sideOffset={sideOffset} arrow={arrow}>
                            {shortcut ? (
                                <span className="flex items-center gap-2">
                                    {content}
                                    <span className="text-muted">{shortcut}</span>
                                </span>
                            ) : (
                                content
                            )}
                        </TooltipContent>
                    </>
                )}
            </TooltipPrimitive.Root>
        </TriggerContext>
    );
}

function TooltipTrigger({
    delay,
    closeDelay,
    closeOnClick,
    ...props
}: TooltipPrimitive.Trigger.Props) {
    const inherited = useContext(TriggerContext);
    return (
        <TooltipPrimitive.Trigger
            delay={delay ?? inherited.delay}
            closeDelay={closeDelay ?? inherited.closeDelay}
            closeOnClick={closeOnClick ?? inherited.closeOnClick ?? false}
            {...props}
        />
    );
}

export interface TooltipContentProps
    extends TooltipPrimitive.Popup.Props,
        Pick<
            TooltipPrimitive.Positioner.Props,
            "side" | "align" | "sideOffset" | "alignOffset" | "collisionPadding"
        > {
    arrow?: boolean;
    container?: TooltipPrimitive.Portal.Props["container"];
}

function TooltipContent({
    side = "top",
    align = "center",
    sideOffset,
    alignOffset,
    collisionPadding = 8,
    arrow = false,
    container,
    className,
    children,
    ...props
}: TooltipContentProps) {
    return (
        <TooltipPrimitive.Portal container={container}>
            <TooltipPrimitive.Positioner
                side={side}
                align={align}
                sideOffset={sideOffset ?? (arrow ? 10 : 6)}
                alignOffset={alignOffset}
                collisionPadding={collisionPadding}
            >
                <TooltipPrimitive.Popup
                    className={(state) =>
                        cn(
                            "relative max-w-xs rounded-md border border-border bg-raised px-2 py-1 text-xs text-text shadow-md shadow-shadow/60",
                            "origin-(--transform-origin) transition-[opacity,scale]",
                            "data-starting-style:scale-95 data-starting-style:opacity-0",
                            "data-ending-style:scale-95 data-ending-style:opacity-0",
                            "data-instant:transition-none",
                            typeof className === "function" ? className(state) : className,
                        )
                    }
                    {...props}
                >
                    {children}
                    {arrow && <TooltipArrow />}
                </TooltipPrimitive.Popup>
            </TooltipPrimitive.Positioner>
        </TooltipPrimitive.Portal>
    );
}

function TooltipArrow() {
    return (
        <TooltipPrimitive.Arrow
            className={cn(
                "size-2.5 rotate-45 border border-border bg-raised",
                "data-[side=top]:-bottom-1.25 data-[side=top]:[clip-path:polygon(100%_0,100%_100%,0_100%)]",
                "data-[side=bottom]:-top-1.25 data-[side=bottom]:[clip-path:polygon(0_0,100%_0,0_100%)]",
                "data-[side=left]:-right-1.25 data-[side=left]:[clip-path:polygon(0_0,100%_0,100%_100%)]",
                "data-[side=right]:-left-1.25 data-[side=right]:[clip-path:polygon(0_0,100%_100%,0_100%)]",
                "data-[side=inline-start]:-right-1.25 data-[side=inline-start]:[clip-path:polygon(0_0,100%_0,100%_100%)]",
                "data-[side=inline-end]:-left-1.25 data-[side=inline-end]:[clip-path:polygon(0_0,100%_100%,0_100%)]",
            )}
        />
    );
}

function TooltipProvider({ delay = 150, ...props }: TooltipPrimitive.Provider.Props) {
    return <TooltipPrimitive.Provider delay={delay} {...props} />;
}

Tooltip.Provider = TooltipProvider;
Tooltip.Trigger = TooltipTrigger;
Tooltip.Content = TooltipContent;
