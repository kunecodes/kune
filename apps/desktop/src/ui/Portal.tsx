import { useLayoutEffect, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";

type PortalTarget = HTMLElement | ShadowRoot | null;

export interface PortalProps {
    children?: ReactNode;
    container?: PortalTarget | RefObject<PortalTarget>;
}

export function Portal({ children, container }: PortalProps) {
    const [target, setTarget] = useState<PortalTarget>(null);

    useLayoutEffect(() => {
        const resolved = isRef(container) ? container.current : container;
        setTarget(resolved ?? document.body);
    }, [container]);

    return target ? createPortal(children, target) : null;
}

function isRef(value: PortalProps["container"]): value is RefObject<PortalTarget> {
    return value != null && "current" in value;
}
