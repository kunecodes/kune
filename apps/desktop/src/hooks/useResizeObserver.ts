import { type RefObject, useLayoutEffect, useRef } from "react";

export function useResizeObserver<T extends Element>(
    ref: RefObject<T | null>,
    onResize: (el: T, entry?: ResizeObserverEntry) => void,
): void {
    const latest = useRef(onResize);
    useLayoutEffect(() => {
        latest.current = onResize;
    });
    useLayoutEffect(() => {
        const el = ref.current;
        if (!el) return;
        latest.current(el);
        const observer = new ResizeObserver(([entry]) => latest.current(el, entry));
        observer.observe(el);
        return () => observer.disconnect();
    }, [ref]);
}
