import type { ReactNode } from "react";

export function Stage({ children }: { children: ReactNode }) {
    return (
        <section data-slot="stage" className="flex min-w-120 flex-1 flex-col overflow-hidden">
            {children}
        </section>
    );
}
