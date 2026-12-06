import { type ComponentProps, type ReactNode, useEffect, useState } from "react";
import { cn } from "@/lib/cn";

const animations = {
    shimmer: cn(
        "bg-linear-90 from-transparent from-35% via-shimmer via-50% to-transparent to-65%",
        "bg-fixed bg-size-[200vw_100%] bg-no-repeat animate-skeleton-shimmer",
        "motion-reduce:animate-none motion-reduce:bg-none",
    ),
    pulse: "animate-skeleton-pulse motion-reduce:animate-none",
    none: "",
} as const;

export type SkeletonAnimation = keyof typeof animations;

export interface SkeletonProps extends ComponentProps<"div"> {
    animation?: SkeletonAnimation;
}

export function Skeleton({ animation = "shimmer", className, ...props }: SkeletonProps) {
    return (
        <div
            data-slot="skeleton"
            aria-hidden
            className={cn("shrink-0 rounded-md bg-raised", animations[animation], className)}
            {...props}
        />
    );
}

export interface SkeletonTextProps extends ComponentProps<"div"> {
    lines?: number;
    animation?: SkeletonAnimation;
}

function SkeletonText({ lines = 3, animation, className, ...props }: SkeletonTextProps) {
    return (
        <div data-slot="skeleton-text" aria-hidden className={cn("flex w-full flex-col gap-2", className)} {...props}>
            {Array.from({ length: lines }, (_, i) => (
                <Skeleton
                    key={i}
                    animation={animation}
                    className={cn("h-3 rounded-sm", i === lines - 1 && lines > 1 ? "w-3/5" : "w-full")}
                />
            ))}
        </div>
    );
}

export interface SkeletonDelayProps {
    ms?: number;
    children: ReactNode;
}

// Holds children back for `ms` after mount, so loads that finish quickly never flash a skeleton.
function SkeletonDelay({ ms = 150, children }: SkeletonDelayProps) {
    const [shown, setShown] = useState(ms <= 0);
    useEffect(() => {
        if (ms <= 0) return;
        const timer = setTimeout(() => setShown(true), ms);
        return () => clearTimeout(timer);
    }, [ms]);
    return shown ? children : null;
}

Skeleton.Text = SkeletonText;
Skeleton.Delay = SkeletonDelay;
