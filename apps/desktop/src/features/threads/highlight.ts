import type { ThemedTokenWithVariants } from "shiki/core";
import { createHighlighterCore, type HighlighterCore } from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";
import { bundledLanguages } from "shiki/langs";

export type Tokens = ThemedTokenWithVariants[][];

const THEMES = { dark: "github-dark-default", light: "github-light-default" } as const;

let highlighter: Promise<HighlighterCore> | undefined;

// Built on first use; grammars load on demand, one chunk per language.
const getHighlighter = () =>
    (highlighter ??= createHighlighterCore({
        themes: [import("shiki/themes/github-dark-default.mjs"), import("shiki/themes/github-light-default.mjs")],
        langs: [],
        engine: createJavaScriptRegexEngine({ forgiving: true })
    }));

const loading = new Map<string, Promise<void>>();

function load(h: HighlighterCore, lang: string): Promise<void> {
    let pending = loading.get(lang);
    if (!pending) {
        pending = h.loadLanguage(bundledLanguages[lang as keyof typeof bundledLanguages]());
        loading.set(lang, pending);
    }
    return pending;
}

// Tokens for both appearances, or undefined for a language Shiki doesn't know.
export async function highlight(code: string, language: string): Promise<Tokens | undefined> {
    const lang = language.toLowerCase();
    if (!Object.hasOwn(bundledLanguages, lang)) return undefined;
    const h = await getHighlighter();
    await load(h, lang);
    return h.codeToTokensWithThemes(code, { lang, themes: THEMES });
}
