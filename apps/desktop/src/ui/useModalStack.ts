import { createContext, useContext, type ReactNode } from "react";
import type { ModalSize } from "@/ui/Modal";

export interface ModalStackItemControls {
    id: string;
    close: () => void;
}

export interface ModalStackItem {
    content: ReactNode | ((controls: ModalStackItemControls) => ReactNode);
    size?: ModalSize;
    showCloseButton?: boolean;
    disablePointerDismissal?: boolean;
    onClose?: () => void;
}

export interface ModalStackApi {
    open: (item: ModalStackItem) => string;
    close: (id?: string) => void;
    closeAll: () => void;
    count: number;
}

export const ModalStackContext = createContext<ModalStackApi | null>(null);

export function useModalStack(): ModalStackApi {
    const api = useContext(ModalStackContext);
    if (!api) throw new Error("useModalStack must be used inside <ModalStack>.");
    return api;
}
