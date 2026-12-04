import type { ReactNode } from "react";
import { Toast as ToastPrimitive } from "@base-ui/react/toast";
import type {
    ToastManagerAddOptions,
    ToastManagerPromiseOptions,
    ToastManagerUpdateOptions,
} from "@base-ui/react/toast";
import { CheckCircleIcon, InfoIcon, WarningIcon, XCircleIcon, XIcon } from "@phosphor-icons/react";
import { cn } from "@/lib/cn";
import { Button } from "@/ui/Button";
import { Spinner } from "@/ui/Spinner";

export type ToastType = "default" | "success" | "error" | "warning" | "info" | "loading";

type ToastOptions = Omit<ToastManagerAddOptions<object>, "title" | "type"> & {
    action?: { label: string; onClick: () => void };
};

const manager = ToastPrimitive.createToastManager();

function show(type: ToastType, title: ReactNode, { action, ...options }: ToastOptions = {}) {
    return manager.add({
        ...options,
        title,
        type,
        priority: options.priority ?? (type === "error" ? "high" : "low"),
        timeout: options.timeout ?? (type === "loading" ? 0 : undefined),
        actionProps: action ? { children: action.label, onClick: action.onClick } : options.actionProps,
    });
}

// Base UI's promise() treats a bare string as the description; we want it as the title.
function asTitle<T extends object>(option: string | ToastManagerUpdateOptions<T>) {
    return typeof option === "string" ? { title: option } : option;
}

export const toast =Object.assign((title: ReactNode, options?: ToastOptions) => show("default", title, options), {
    success: (title: ReactNode, options?: ToastOptions) => show("success", title, options),
    error: (title: ReactNode, options?: ToastOptions) => show("error", title, options),
    warning: (title: ReactNode, options?: ToastOptions) => show("warning", title, options),
    info: (title: ReactNode, options?: ToastOptions) => show("info", title, options),
    loading: (title: ReactNode, options?: ToastOptions) => show("loading", title, options),
    promise: <T,>(promise: Promise<T>, { loading, success, error }: ToastManagerPromiseOptions<T, object>) =>
        manager.promise(promise, {
            loading: asTitle(loading),
            success: typeof success === "function" ? (value: T) => asTitle(success(value)) : asTitle(success),
            error: typeof error === "function" ? (reason: unknown) => asTitle(error(reason)) : asTitle(error),
        }),
    update: manager.update,
    dismiss: manager.close,
});

const icons: Record<ToastType, ReactNode> = {
    default: null,
    success: <CheckCircleIcon weight="fill" className="text-success" />,
    error: <XCircleIcon weight="fill" className="text-danger" />,
    warning: <WarningIcon weight="fill" className="text-warning" />,
    info: <InfoIcon weight="fill" className="text-info" />,
    loading: <Spinner className="size-4" />,
};

export function ToastProvider({ children }: { children: ReactNode }) {
    return (
        <ToastPrimitive.Provider toastManager={manager} limit={4}>
            {children}
            <ToastPrimitive.Portal>
                <ToastPrimitive.Viewport className="fixed right-4 bottom-4 z-50 w-80 outline-none">
                    <ToastList />
                </ToastPrimitive.Viewport>
            </ToastPrimitive.Portal>
        </ToastPrimitive.Provider>
    );
}

// Stacking follows Base UI's stacked-toast recipe: collapsed toasts peek behind the
// frontmost one and spread out (data-expanded) on hover/focus.
const rootClass = cn(
    "[--gap:0.5rem] [--peek:0.5rem] [--scale:calc(max(0,1-(var(--toast-index)*0.05)))] [--shrink:calc(1-var(--scale))]",
    "[--height:var(--toast-frontmost-height,var(--toast-height))]",
    "[--offset-y:calc(var(--toast-offset-y)*-1+var(--toast-index)*var(--gap)*-1+var(--toast-swipe-movement-y))]",
    "absolute right-0 bottom-0 z-[calc(1000-var(--toast-index))] w-full origin-bottom select-none",
    "h-(--height) data-expanded:h-(--toast-height)",
    "rounded-lg border border-border bg-surface bg-clip-padding text-text shadow-lg shadow-shadow/80",
    "[transform:translateX(var(--toast-swipe-movement-x))_translateY(calc(var(--toast-swipe-movement-y)-var(--toast-index)*var(--peek)-var(--shrink)*var(--height)))_scale(var(--scale))]",
    "data-expanded:[transform:translateX(var(--toast-swipe-movement-x))_translateY(var(--offset-y))]",
    "data-starting-style:[transform:translateY(150%)]",
    "data-ending-style:opacity-0 data-limited:opacity-0",
    "[&[data-ending-style]:not([data-limited]):not([data-swipe-direction])]:[transform:translateY(150%)]",
    "data-ending-style:data-[swipe-direction=down]:[transform:translateY(calc(var(--toast-swipe-movement-y)+150%))]",
    "data-ending-style:data-[swipe-direction=right]:[transform:translateX(calc(var(--toast-swipe-movement-x)+150%))_translateY(var(--offset-y))]",
    "after:absolute after:top-full after:left-0 after:h-[calc(var(--gap)+1px)] after:w-full after:content-['']",
    "[transition:transform_0.45s_cubic-bezier(0.22,1,0.36,1),opacity_0.45s,height_0.15s]",
    "motion-reduce:[transition:opacity_0.2s]",
);

function ToastList() {
    const { toasts } = ToastPrimitive.useToastManager();

    return toasts.map((t) => {
        const type = (t.type ?? "default") as ToastType;
        const icon = icons[type];

        return (
            <ToastPrimitive.Root key={t.id} toast={t} swipeDirection={["right", "down"]} className={rootClass}>
                <ToastPrimitive.Content
                    className={cn(
                        "flex items-start gap-2.5 overflow-hidden py-3 pr-9 pl-3 transition-opacity duration-200",
                        "data-behind:pointer-events-none data-behind:opacity-0",
                        "data-expanded:pointer-events-auto data-expanded:opacity-100",
                    )}
                >
                    {icon && <span className="flex h-5 shrink-0 items-center [&_svg]:size-4">{icon}</span>}
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <ToastPrimitive.Title className="text-base leading-5 font-medium text-text" />
                        <ToastPrimitive.Description className="text-sm text-muted" />
                        {t.actionProps && (
                            <ToastPrimitive.Action
                                render={<Button variant="secondary" size="xs" />}
                                className="mt-2 self-start"
                            />
                        )}
                    </div>
                    <ToastPrimitive.Close
                        render={<Button variant="ghost" size="icon-xs" />}
                        aria-label="Dismiss"
                        className="absolute top-2 right-2 size-6 text-muted hover:text-text"
                    >
                        <XIcon />
                    </ToastPrimitive.Close>
                </ToastPrimitive.Content>
            </ToastPrimitive.Root>
        );
    });
}
