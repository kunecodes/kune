import type { ComponentProps } from "react";
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import { XIcon } from "@phosphor-icons/react";
import { cn } from "@/lib/cn";
import { Button } from "@/ui/Button";

type ClassName<State> = string | ((state: State) => string | undefined) | undefined;

function withBase<State>(base: string, className: ClassName<State>) {
    return (state: State) => cn(base, typeof className === "function" ? className(state) : className);
}

const sizes = {
    sm: "max-w-sm",
    md: "max-w-lg",
    lg: "max-w-2xl",
    xl: "max-w-4xl",
} as const;

export type ModalSize = keyof typeof sizes;

export function Modal(props: DialogPrimitive.Root.Props) {
    return <DialogPrimitive.Root {...props} />;
}

export interface ModalContentProps extends DialogPrimitive.Popup.Props {
    size?: ModalSize;
    showCloseButton?: boolean;
    container?: DialogPrimitive.Portal.Props["container"];
}

function ModalContent({
    size = "md",
    showCloseButton = true,
    container,
    className,
    children,
    ...props
}: ModalContentProps) {
    return (
        <DialogPrimitive.Portal container={container}>
            <DialogPrimitive.Backdrop
                className={cn(
                    "fixed inset-0 bg-black/60 transition-opacity duration-150 ease-out",
                    "data-starting-style:opacity-0 data-ending-style:opacity-0",
                )}
            />
            <DialogPrimitive.Viewport className="fixed inset-0 flex items-center justify-center p-4">
                <div data-tauri-drag-region className="absolute inset-x-0 top-0 h-9 select-none" />
                <DialogPrimitive.Popup
                    className={withBase(
                        cn(
                            "relative flex max-h-full w-full flex-col gap-4 rounded-md border border-border bg-surface p-4 text-text shadow-2xl shadow-black/50 outline-none",
                            "transition-[opacity,scale] duration-150 ease-out",
                            "data-starting-style:scale-95 data-starting-style:opacity-0",
                            "data-ending-style:scale-95 data-ending-style:opacity-0",
                            "data-nested-dialog-open:scale-[calc(1-0.04*var(--nested-dialogs))]",
                            "after:pointer-events-none after:absolute after:inset-0 after:rounded-[inherit] after:bg-black/0 after:transition-colors after:duration-150",
                            "data-nested-dialog-open:after:bg-black/40",
                            showCloseButton && "[&_[data-slot=modal-header]]:pr-8",
                            sizes[size],
                        ),
                        className,
                    )}
                    {...props}
                >
                    {children}
                    {showCloseButton && (
                        <DialogPrimitive.Close
                            render={<Button variant="ghost" size="icon-sm" />}
                            aria-label="Close"
                            className="absolute top-2 right-2 text-muted hover:text-text"
                        >
                            <XIcon />
                        </DialogPrimitive.Close>
                    )}
                </DialogPrimitive.Popup>
            </DialogPrimitive.Viewport>
        </DialogPrimitive.Portal>
    );
}

function ModalHeader({ className, ...props }: ComponentProps<"div">) {
    return <div data-slot="modal-header" className={cn("flex flex-col gap-1.5", className)} {...props} />;
}

function ModalTitle({ className, ...props }: DialogPrimitive.Title.Props) {
    return (
        <DialogPrimitive.Title
            className={withBase("text-base leading-tight font-semibold text-text", className)}
            {...props}
        />
    );
}

function ModalDescription({ className, ...props }: DialogPrimitive.Description.Props) {
    return <DialogPrimitive.Description className={withBase("text-sm text-muted", className)} {...props} />;
}

function ModalBody({ className, ...props }: ComponentProps<"div">) {
    return (
        <div
            data-slot="modal-body"
            className={cn("-mx-4 min-h-0 flex-1 overflow-y-auto px-4 text-sm", className)}
            {...props}
        />
    );
}

function ModalFooter({ className, ...props }: ComponentProps<"div">) {
    return (
        <div
            data-slot="modal-footer"
            className={cn("flex flex-col-reverse gap-2 sm:flex-row sm:justify-end", className)}
            {...props}
        />
    );
}

Modal.Trigger = DialogPrimitive.Trigger;
Modal.Content = ModalContent;
Modal.Header = ModalHeader;
Modal.Title = ModalTitle;
Modal.Description = ModalDescription;
Modal.Body = ModalBody;
Modal.Footer = ModalFooter;
Modal.Close = DialogPrimitive.Close;
