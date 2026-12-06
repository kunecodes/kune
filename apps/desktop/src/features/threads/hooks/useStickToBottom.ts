import { type RefObject, useLayoutEffect, useRef } from "react";

const PIN_SLACK = 40;

// Keeps a scroller at the bottom as `content` changes, unless the user scrolled up.
export function useStickToBottom(
    scrollerRef: RefObject<HTMLElement | null>,
    content: unknown
) {
    const pinnedRef = useRef(true);

    useLayoutEffect(() => {
        const scroller = scrollerRef.current;
        if (scroller && pinnedRef.current)
            scroller.scrollTop = scroller.scrollHeight;
    }, [scrollerRef, content]);

    const onScroll = () => {
        const scroller = scrollerRef.current;
        if (!scroller) return;
        pinnedRef.current =
            scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <
            PIN_SLACK;
    };

    const pin = () => {
        pinnedRef.current = true;
    };

    return { onScroll, pin };
}
