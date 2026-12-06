import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";

// Within this many pixels of the end counts as at the end.
const PIN_SLACK = 40;

// Where each thread was left when scrolled up, so switching back doesn't lose the place.
const leftAt = new Map<string, number>();

interface Options {
    id: string;
    scrollerRef: RefObject<HTMLElement | null>;
    contentRef: RefObject<HTMLElement | null>;
    // Changes when new content arrives.
    content: unknown;
    // While true, growth of any kind (streamed text laying out, a line opening) keeps the end in view.
    // Otherwise only new content does, so opening a fold doesn't throw it out of view.
    live: boolean;
}

// Keeps a scroller at the end as content arrives, until the user scrolls up; scrolling back
// to the end (or `jumpToEnd`) picks it up again.
export function useStickToBottom({ id, scrollerRef, contentRef, content, live }: Options) {
    const pinnedRef = useRef(!leftAt.has(id));
    const lastTopRef = useRef(0);
    const liveRef = useRef(live);
    liveRef.current = live;
    const [away, setAway] = useState(false);

    const gapOf = (s: HTMLElement) => s.scrollHeight - s.scrollTop - s.clientHeight;

    const follow = () => {
        const s = scrollerRef.current;
        if (!s) return;
        if (pinnedRef.current) s.scrollTop = s.scrollHeight;
        lastTopRef.current = s.scrollTop;
        setAway(!pinnedRef.current && gapOf(s) >= PIN_SLACK);
    };

    useLayoutEffect(() => {
        const s = scrollerRef.current;
        const top = leftAt.get(id);
        if (s && top !== undefined) s.scrollTop = top;
    }, [id, scrollerRef]);

    useLayoutEffect(follow, [content]);

    useEffect(() => {
        const s = scrollerRef.current;
        const c = contentRef.current;
        if (!s || !c) return;
        const observer = new ResizeObserver((entries) => {
            if (liveRef.current || entries.some((e) => e.target === s)) return follow();
            pinnedRef.current = gapOf(s) < PIN_SLACK;
            setAway(!pinnedRef.current);
        });
        observer.observe(s);
        observer.observe(c);
        return () => observer.disconnect();
    }, [scrollerRef, contentRef]);

    const onScroll = () => {
        const s = scrollerRef.current;
        if (!s) return;
        const top = s.scrollTop;
        const atEnd = gapOf(s) < PIN_SLACK;
        // Only a move up lets go: content growing or a smooth scroll down never does.
        if (atEnd) pinnedRef.current = true;
        else if (top < lastTopRef.current) pinnedRef.current = false;
        lastTopRef.current = top;
        setAway(!pinnedRef.current && !atEnd);
        if (pinnedRef.current) leftAt.delete(id);
        else leftAt.set(id, top);
    };

    const pin = () => {
        pinnedRef.current = true;
        leftAt.delete(id);
        setAway(false);
    };

    const jumpToEnd = () => {
        const s = scrollerRef.current;
        if (!s) return;
        pin();
        const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
        s.scrollTo({ top: s.scrollHeight, behavior: reduce ? "auto" : "smooth" });
    };

    return { onScroll, pin, jumpToEnd, away };
}
