import {
    type ComponentProps,
    createElement,
    Fragment,
    isValidElement,
    type JSX,
    memo,
    type ReactNode,
    useEffect,
    useId,
    useState
} from "react";
import ReactMarkdown, { type Components, type ExtraProps } from "react-markdown";
import remarkGfm from "remark-gfm";
import { CopyAction } from "@/features/threads/components/timeline/Line";
import { highlight, type Tokens } from "@/features/threads/highlight";
import { useTheme } from "@/features/theme/hooks/useTheme";
import { cn } from "@/lib/cn";
import { openLink } from "@/lib/links";

const REMARK_PLUGINS = [remarkGfm];

const FONT_ITALIC = 1;
const FONT_BOLD = 2;
const FONT_UNDERLINE = 4;

const linkClassName = "text-accent underline decoration-accent/40 underline-offset-2 transition-colors hover:decoration-accent";

const isExternal = (href: string | undefined): href is string => !!href && /^(?:https?:|mailto:)/i.test(href);

const smooth = (): ScrollBehavior =>
    window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";

function decode(id: string): string {
    try {
        return decodeURIComponent(id);
    } catch {
        return id;
    }
}

// An element with base classes; ids, data attributes and markdown's own classes pass through.
function styled<T extends keyof JSX.IntrinsicElements>(tag: T, base: string) {
    return function Styled({ node: _node, className, ...props }: ComponentProps<T> & ExtraProps) {
        return createElement(tag, { ...(props as object), className: cn(base, className) });
    };
}

// Highlights once the grammar is in; while code streams, the last result covers what it can
// and the newest text shows plain after it, so nothing flickers.
function HighlightedCode({ text, language }: { text: string; language?: string }) {
    const { appearance } = useTheme();
    const [result, setResult] = useState<{ code: string; tokens: Tokens }>();

    useEffect(() => {
        if (!language) return;
        highlight(text, language)
            .then((tokens) => tokens && setResult({ code: text, tokens }))
            .catch(() => {});
    }, [text, language]);

    if (!result || !text.startsWith(result.code)) return text;
    return (
        <>
            {result.tokens.map((line, i) => (
                <Fragment key={i}>
                    {i > 0 && "\n"}
                    {line.map((token, j) => {
                        const style = token.variants[appearance];
                        const font = style?.fontStyle ?? 0;
                        return (
                            <span
                                key={j}
                                style={{
                                    color: style?.color,
                                    fontStyle: font & FONT_ITALIC ? "italic" : undefined,
                                    fontWeight: font & FONT_BOLD ? 600 : undefined,
                                    textDecoration: font & FONT_UNDERLINE ? "underline" : undefined
                                }}
                            >
                                {token.content}
                            </span>
                        );
                    })}
                </Fragment>
            ))}
            {text.slice(result.code.length)}
        </>
    );
}

function CodeBlock({ children }: { children?: ReactNode }) {
    const code = isValidElement<{ className?: string; children?: ReactNode }>(children) ? children.props : undefined;
    const text = String(code?.children ?? "").replace(/\n$/, "");
    const language = /language-([\w+#.-]+)/.exec(code?.className ?? "")?.[1];
    return (
        <div className="group/code overflow-hidden rounded-[9px] border border-border/80 bg-surface">
            <div className="flex h-7 items-center justify-between border-b border-border/70 pr-1.5 pl-3 text-sm text-muted/80">
                <span className="font-mono">{language ?? "text"}</span>
                <span className="opacity-0 transition-opacity group-hover/code:opacity-100 has-focus-visible:opacity-100">
                    <CopyAction label="Copy code" text={text} />
                </span>
            </div>
            <pre className="overflow-x-auto px-3 py-2 font-mono text-sm leading-[18px] text-text/90">
                <code className="font-[inherit]">
                    <HighlightedCode text={text} language={language} />
                </code>
            </pre>
        </div>
    );
}

function Link({ node: _node, href, className, children, ...props }: ComponentProps<"a"> & ExtraProps) {
    // Footnote references and their way back.
    if (href?.startsWith("#"))
        return (
            <a
                {...props}
                href={href}
                onClick={(e) => {
                    e.preventDefault();
                    document.getElementById(decode(href.slice(1)))?.scrollIntoView({ block: "center", behavior: smooth() });
                }}
                className={cn("text-accent no-underline hover:underline", className)}
            >
                {children}
            </a>
        );
    if (isExternal(href))
        return (
            <a
                {...props}
                href={href}
                title={href}
                onClick={(e) => {
                    e.preventDefault();
                    openLink(href);
                }}
                className={cn(linkClassName, className)}
            >
                {children}
            </a>
        );
    return (
        <span title={href} className="text-text">
            {children}
        </span>
    );
}

const COMPONENTS: Components = {
    h1: styled("h1", "text-[1.25em] leading-snug font-semibold text-text"),
    h2: styled("h2", "text-[1.125em] leading-snug font-semibold text-text"),
    h3: styled("h3", "font-semibold text-text"),
    h4: styled("h4", "font-semibold text-text"),
    h5: styled("h5", "font-semibold text-text/85"),
    h6: styled("h6", "font-semibold text-muted"),
    p: styled("p", ""),
    strong: styled("strong", "font-semibold text-text"),
    em: styled("em", "italic"),
    del: styled("del", "text-muted line-through"),
    sup: styled("sup", "relative -top-[0.45em] align-baseline text-[0.75em] leading-none"),
    a: Link,
    // Remote images would load from wherever the agent pointed; show them as links instead.
    img: ({ src, alt }) =>
        typeof src === "string" && isExternal(src) ? (
            <a
                href={src}
                title={src}
                onClick={(e) => {
                    e.preventDefault();
                    openLink(src);
                }}
                className={linkClassName}
            >
                {alt || src}
            </a>
        ) : (
            <span className="text-muted">{alt}</span>
        ),
    code: styled("code", "rounded-[4px] bg-surface px-[0.3em] py-[0.1em] font-mono text-[0.875em] text-text/90"),
    pre: ({ children }) => <CodeBlock>{children}</CodeBlock>,
    ul: styled(
        "ul",
        "flex list-disc flex-col gap-1 pl-[1.4em] marker:text-muted [&.contains-task-list]:list-none [&.contains-task-list]:pl-0"
    ),
    ol: styled("ol", "flex list-decimal flex-col gap-1 pl-[1.6em] marker:text-muted marker:tabular-nums"),
    li: styled(
        "li",
        "pl-0.5 [&>ol]:mt-1 [&>p+*]:mt-2 [&>ul]:mt-1 [&.task-list-item]:flex [&.task-list-item]:items-baseline [&.task-list-item]:gap-2 [&.task-list-item]:pl-0"
    ),
    input: ({ checked }) => (
        <input type="checkbox" checked={!!checked} disabled readOnly className="relative top-[1px] size-3.5 shrink-0 accent-accent" />
    ),
    blockquote: styled("blockquote", "flex flex-col gap-2 border-l-2 border-border pl-3 text-muted"),
    hr: () => <hr className="border-border" />,
    // GFM puts footnotes in a section at the end, under a visually hidden "Footnotes" heading.
    section: styled("section", "mt-1 flex flex-col gap-2 border-t border-border pt-3 text-[0.875em] text-muted"),
    table: ({ children }) => (
        <div className="overflow-x-auto rounded-[9px] border border-border/80">
            <table className="w-full border-collapse text-[0.93em]">{children}</table>
        </div>
    ),
    thead: styled("thead", "bg-surface"),
    tr: styled("tr", "border-b border-border/70 last:border-b-0"),
    th: styled("th", "border-r border-border/70 px-2.5 py-1.5 text-left font-medium text-text last:border-r-0"),
    td: styled("td", "border-r border-border/70 px-2.5 py-1.5 align-top last:border-r-0")
};

// Agent text as GitHub-flavoured Markdown. Memoised: a streaming turn re-renders on every delta,
// and only the block still growing should re-parse.
export const Markdown = memo(function Markdown({ text, className }: { text: string; className?: string }) {
    // Footnote ids must be unique per message, not per page.
    const prefix = `${useId()}-`;
    return (
        <div className={cn("flex min-w-0 flex-col gap-3 break-words", className)}>
            <ReactMarkdown
                remarkPlugins={REMARK_PLUGINS}
                remarkRehypeOptions={{ clobberPrefix: prefix }}
                components={COMPONENTS}
            >
                {text}
            </ReactMarkdown>
        </div>
    );
});
