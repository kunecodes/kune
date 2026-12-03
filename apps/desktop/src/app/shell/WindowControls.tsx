import { ArrowsInSimpleIcon, ArrowsOutSimpleIcon, MinusIcon, XIcon } from "@phosphor-icons/react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useWindowState } from "@/hooks/useWindowState";
import { cn } from "@/lib/cn";
import { isTauri } from "@/lib/platform";
import { Button, type ButtonProps } from "@/ui";

type AppWindow = ReturnType<typeof getCurrentWindow>;

function runOnWindow(action: (win: AppWindow) => unknown) {
    if (!isTauri) return;
    void action(getCurrentWindow());
}

export function WindowControls() {
    const { maximized } = useWindowState();

    return (
        <div className="flex h-full shrink-0 items-center gap-0.5 pr-2 pl-1">
            <ControlButton label="Minimize" onClick={() => runOnWindow((win) => win.minimize())}>
                <MinusIcon />
            </ControlButton>
            <ControlButton
                label={maximized ? "Restore" : "Maximize"}
                onClick={() => runOnWindow((win) => win.toggleMaximize())}
            >
                {maximized ? <ArrowsInSimpleIcon /> : <ArrowsOutSimpleIcon />}
            </ControlButton>
            <ControlButton
                label="Close"
                className="hover:bg-danger/15 hover:text-danger active:bg-danger/25"
                onClick={() => runOnWindow((win) => win.close())}
            >
                <XIcon />
            </ControlButton>
        </div>
    );
}

function ControlButton({ label, className, ...props }: Omit<ButtonProps, "className"> & { label: string; className?: string }) {
    return (
        <Button
            variant="ghost"
            size="icon-sm"
            aria-label={label}
            tabIndex={-1}
            className={cn("text-muted hover:text-text size-6", className)}
            {...props}
        />
    );
}
