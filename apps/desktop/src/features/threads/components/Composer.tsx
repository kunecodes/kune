import {
    type KeyboardEvent,
    useEffect,
    useLayoutEffect,
    useRef,
    useState
} from "react";
import { ArrowUpIcon, PaperclipIcon, StopIcon } from "@phosphor-icons/react";
import { setDraft, useDraft } from "@/features/threads/drafts";
import { useResizeObserver } from "@/hooks/useResizeObserver";
import { cn } from "@/lib/cn";
import { Tooltip } from "@/ui";

const MORPH_MS = 200;
const MORPH_EASING = "cubic-bezier(0.22,1,0.36,1)";
const MIN_MODEL_NAME = 56;

const sendButton = cn(
    "ml-1 inline-flex size-8 shrink-0 items-center justify-center rounded-full outline-none select-none",
    "transition-[color,background-color,scale,opacity] duration-200 ease-out active:scale-[0.96] hover:opacity-90"
);

export interface ComposerProps {
    draftKey: string;
    placeholder?: string;
    running?: boolean;
    onSend?: (prompt: string) => boolean | void;
    onStop?: () => void;
    className?: string;
}

export function Composer({
    draftKey,
    placeholder = "Ask anything",
    running = false,
    onSend,
    onStop,
    className
}: ComposerProps) {
    const draft = useDraft(draftKey);
    const [tall, setTall] = useState(false);
    const [morphing, setMorphing] = useState(false);
    const [, setWidth] = useState(0);

    const fieldRef = useRef<HTMLTextAreaElement>(null);
    const frameRef = useRef<HTMLDivElement>(null);
    const deckRef = useRef<HTMLDivElement>(null);
    const measureRef = useRef<HTMLSpanElement>(null);
    const controlsRef = useRef<HTMLDivElement>(null);
    const chromeRef = useRef(0);
    // Widest the deck has been while the controls overflowed the one-row shape; at or below it, stay two rows.
    const crampedAtRef = useRef(0);
    const slotRef = useRef<{ tall: boolean; x: number; y: number } | null>(
        null
    );

    // The room the field gets is only measurable in the one-row shape, so it's remembered from there.
    const measure = () => {
        const deck = deckRef.current;
        const field = fieldRef.current;
        const span = measureRef.current;
        const controls = controlsRef.current;
        if (!deck || !field || !span || !controls) return;

        const deckWidth = deck.getBoundingClientRect().width;
        if (!tall) {
            chromeRef.current = deckWidth - field.getBoundingClientRect().width;
            const buttons = controls.querySelectorAll(":scope > button");
            const overflowing =
                controls.scrollWidth > controls.clientWidth ||
                Array.from(buttons).some(
                    (button) => button.scrollWidth > button.clientWidth
                );
            if (overflowing)
                crampedAtRef.current = Math.max(
                    crampedAtRef.current,
                    deckWidth
                );
            const name = controls.querySelector("[data-model-name]");
            const lacks = name
                ? Math.min(name.scrollWidth, MIN_MODEL_NAME) - name.clientWidth
                : 0;
            if (lacks > 0)
                crampedAtRef.current = Math.max(
                    crampedAtRef.current,
                    deckWidth + lacks - 1
                );
        }
        const style = getComputedStyle(field);
        const room =
            deckWidth -
            chromeRef.current -
            parseFloat(style.paddingLeft) -
            parseFloat(style.paddingRight);
        const next =
            deckWidth <= crampedAtRef.current ||
            draft.includes("\n") ||
            span.getBoundingClientRect().width > room;

        if (next !== tall) {
            setTall(next);
            setMorphing(true);
        }
    };

    // FLIP the field between its two slots, measured from the deck's bottom where the frame anchors it.
    useLayoutEffect(() => {
        const deck = deckRef.current;
        const field = fieldRef.current;
        if (!deck || !field) return;
        const slot = {
            tall,
            x:
                field.offsetLeft +
                parseFloat(getComputedStyle(field).paddingLeft),
            y: field.offsetTop - deck.offsetHeight
        };
        const previous = slotRef.current;
        slotRef.current = slot;
        if (!previous || previous.tall === tall) return;
        if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
        field.animate(
            [
                {
                    transform: `translate(${previous.x - slot.x}px, ${previous.y - slot.y}px)`
                },
                { transform: "none" }
            ],
            { duration: MORPH_MS, easing: MORPH_EASING }
        );
    });

    useLayoutEffect(measure);

    useEffect(() => {
        const field = fieldRef.current;
        field?.setSelectionRange(field.value.length, field.value.length);
    }, [draftKey]);

    useEffect(() => {
        if (!morphing) return;
        const timer = window.setTimeout(() => setMorphing(false), MORPH_MS);
        return () => window.clearTimeout(timer);
    }, [morphing]);

    // Written straight to the element: a state update would clip a new line for a frame.
    useResizeObserver(deckRef, (deck) => {
        const frame = frameRef.current;
        if (!frame) return;
        frame.style.height = `${deck.offsetHeight}px`;
        setWidth(deck.clientWidth);
    });

    const prompt = draft.trim();

    const submit = () => {
        if (!prompt) return;
        if (onSend?.(prompt) === false) return;
        setDraft(draftKey, "");
    };

    const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
        if (
            event.key !== "Enter" ||
            event.shiftKey ||
            event.nativeEvent.isComposing
        )
            return;
        event.preventDefault();
        submit();
    };

    return (
        <form
            onSubmit={(event) => {
                event.preventDefault();
                submit();
            }}
            className={cn(
                "relative flex w-full flex-col rounded-[22px] border border-border bg-surface p-1.5 transition-colors",
                "focus-within:border-[color-mix(in_srgb,var(--color-border)_75%,var(--color-muted))]",
                className
            )}
        >
            {/* Anchored to the bottom so the height animation reveals the top row and the controls never move. */}
            <div
                ref={frameRef}
                data-morph={morphing || undefined}
                className={cn(
                    "-m-1.5 box-content flex flex-col justify-end overflow-hidden p-1.5",
                    "transition-[height] duration-0 ease-[cubic-bezier(0.22,1,0.36,1)]",
                    "data-morph:duration-200 motion-reduce:transition-none"
                )}
            >
                <div
                    ref={deckRef}
                    data-tall={tall || undefined}
                    className="group/deck relative grid shrink-0 grid-cols-[auto_minmax(8rem,1fr)_minmax(0,auto)] items-end gap-x-1 data-tall:gap-y-1.5"
                >
                    <span
                        ref={measureRef}
                        aria-hidden="true"
                        className="invisible absolute text-md leading-6 whitespace-pre"
                    >
                        {draft === "" ? placeholder : draft}
                    </span>

                    <Tooltip content="Attach files">
                        <button
                            type="button"
                            aria-label="Attach files"
                            className={cn(
                                "col-start-1 row-start-1 inline-flex size-8 items-center justify-center rounded-full text-muted outline-none transition-colors duration-150 select-none",
                                "hover:bg-hover hover:text-text group-data-tall/deck:row-start-2"
                            )}
                        >
                            <PaperclipIcon className="size-4" />
                        </button>
                    </Tooltip>

                    <textarea
                        ref={fieldRef}
                        autoFocus
                        rows={1}
                        aria-label="Message"
                        spellCheck={false}
                        value={draft}
                        placeholder={placeholder}
                        onChange={(event) => setDraft(draftKey, event.target.value)}
                        onKeyDown={onKeyDown}
                        className={cn(
                            "col-start-2 row-start-1 block field-sizing-content max-h-74 min-h-8 w-full min-w-0 resize-none overflow-y-auto overscroll-contain bg-transparent px-2 py-1 text-md leading-6 text-text outline-none",
                            "placeholder:text-muted/75 selection:bg-accent selection:text-accent-fg",
                            "group-data-tall/deck:col-span-3 group-data-tall/deck:col-start-1 group-data-tall/deck:px-2.5"
                        )}
                    />

                    <div
                        ref={controlsRef}
                        className="col-start-3 row-start-1 flex min-w-0 items-center justify-end gap-0.5 group-data-tall/deck:col-span-2 group-data-tall/deck:col-start-2 group-data-tall/deck:row-start-2"
                    >
                        <button
                            type="button"
                            aria-label="Model: Opus 5.5"
                            className={cn(
                                "inline-flex h-8 min-w-0 items-center gap-1.5 rounded-full px-2.5",
                                "text-md text-muted outline-none transition-colors duration-150 select-none",
                                "hover:bg-hover hover:text-text data-popup-open:bg-hover data-popup-open:text-text"
                            )}
                        >
                            <span data-model-name className="truncate">
                                Opus 5.5
                            </span>
                            <span className="min-w-0 shrink-1000 truncate text-muted/75">
                                High
                            </span>
                        </button>
                        {running ? (
                            <Tooltip content="Stop">
                                <button
                                    type="button"
                                    aria-label="Stop"
                                    onClick={onStop}
                                    className={cn(sendButton, "bg-text text-surface")}
                                >
                                    <StopIcon className="size-3.5" weight="fill" />
                                </button>
                            </Tooltip>
                        ) : (
                            <Tooltip content="Send" shortcut="Enter">
                                <button
                                    type="submit"
                                    aria-label="Send"
                                    disabled={!prompt}
                                    className={cn(
                                        sendButton,
                                        "bg-accent text-accent-fg",
                                        "disabled:bg-hover disabled:text-muted/75 disabled:hover:opacity-100 disabled:active:scale-100"
                                    )}
                                >
                                    <ArrowUpIcon className="size-4" weight="bold" />
                                </button>
                            </Tooltip>
                        )}
                    </div>
                </div>
            </div>
        </form>
    );
}
