import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ComponentProps, ReactNode } from "react";
import { useWindowState } from "@/hooks/useWindowState";

export function WindowControls() {
    const { maximized } = useWindowState();

    return (
        <div className="flex h-full shrink-0">
            <ControlButton label="Minimize" onClick={() => getCurrentWindow().minimize()}>
                <MinimizeGlyph />
            </ControlButton>
            <ControlButton
                label={maximized ? "Restore" : "Maximize"}
                onClick={() => getCurrentWindow().toggleMaximize()}
            >
                {maximized ? <RestoreGlyph /> : <MaximizeGlyph />}
            </ControlButton>
            <ControlButton
                label="Close"
                onClick={() => getCurrentWindow().close()}
                className="hover:bg-[#c42b1c] hover:text-white active:bg-[#c42b1c]/80"
            >
                <CloseGlyph />
            </ControlButton>
        </div>
    );
}

type ControlButtonProps = {
    label: string;
    onClick: () => void;
    className?: string;
    children: ReactNode;
};

function ControlButton({ label, onClick, className = "", children }: ControlButtonProps) {
    return (
        <button
            type="button"
            aria-label={label}
            title={label}
            tabIndex={-1}
            onClick={onClick}
            className={`flex h-full w-[46px] items-center justify-center text-muted transition-colors duration-100 hover:bg-hover hover:text-text active:bg-raised ${className}`}
        >
            {children}
        </button>
    );
}

function Glyph(props: ComponentProps<"svg">) {
    return (
        <svg
            width="10"
            height="10"
            viewBox="0 0 10 10"
            fill="none"
            stroke="currentColor"
            strokeWidth="1"
            aria-hidden
            {...props}
        />
    );
}

function MinimizeGlyph() {
    return (
        <Glyph shapeRendering="crispEdges">
            <path d="M0 5.5h10" />
        </Glyph>
    );
}

function MaximizeGlyph() {
    return (
        <Glyph shapeRendering="crispEdges">
            <rect x="0.5" y="0.5" width="9" height="9" />
        </Glyph>
    );
}

function RestoreGlyph() {
    return (
        <Glyph shapeRendering="crispEdges">
            <rect x="0.5" y="2.5" width="7" height="7" />
            <path d="M2.5 2.5v-2h7v7h-2" />
        </Glyph>
    );
}

function CloseGlyph() {
    return (
        <Glyph>
            <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" />
        </Glyph>
    );
}
