use std::{
    collections::BTreeSet,
    ops::Range,
    sync::{LazyLock, Mutex, PoisonError},
};

use gpui::SharedString;
use syntect::{
    highlighting::{
        Color, HighlightIterator, HighlightState, Highlighter, ScopeSelectors, StyleModifier,
        Theme, ThemeItem, ThemeSettings,
    },
    parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet},
};

use crate::samples::SAMPLES;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Comment,
    Keyword,
    String,
    Number,
    Constant,
    Function,
    Type,
    Tag,
    Attribute,
    Property,
    Inserted,
    Deleted,
}

impl Token {
    pub const ALL: &[Token] = &TOKENS;

    pub fn name(self) -> &'static str {
        match self {
            Token::Comment => "comment",
            Token::Keyword => "keyword",
            Token::String => "string",
            Token::Number => "number",
            Token::Constant => "constant",
            Token::Function => "function",
            Token::Type => "type",
            Token::Tag => "tag",
            Token::Attribute => "attribute",
            Token::Property => "property",
            Token::Inserted => "inserted",
            Token::Deleted => "deleted",
        }
    }
}

const TOKENS: [Token; 12] = [
    Token::Comment,
    Token::Keyword,
    Token::String,
    Token::Number,
    Token::Constant,
    Token::Function,
    Token::Type,
    Token::Tag,
    Token::Attribute,
    Token::Property,
    Token::Inserted,
    Token::Deleted,
];

// syntect picks the most specific selector, so `keyword.operator` beats `keyword`.
const SELECTORS: &[(&str, Option<Token>)] = &[
    (
        "comment, punctuation.definition.comment",
        Some(Token::Comment),
    ),
    ("string, punctuation.definition.string", Some(Token::String)),
    ("constant.numeric", Some(Token::Number)),
    (
        "constant.language, constant.character, constant.other, support.constant, \
         variable.other.constant, variable.language",
        Some(Token::Constant),
    ),
    ("keyword, storage", Some(Token::Keyword)),
    ("keyword.operator, punctuation", None),
    (
        "entity.name.function, support.function, variable.function, meta.function-call.identifier",
        Some(Token::Function),
    ),
    (
        "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, \
         entity.name.trait, entity.name.interface, entity.other.inherited-class, support.type, \
         support.class, storage.type.primitive, storage.type.numeric",
        Some(Token::Type),
    ),
    ("entity.name.tag", Some(Token::Tag)),
    (
        "entity.other.attribute-name, meta.annotation, meta.attribute.rust",
        Some(Token::Attribute),
    ),
    (
        "support.type.property-name, meta.object-literal.key, variable.other.member, \
         variable.other.property, meta.mapping.key string, entity.name.tag.yaml",
        Some(Token::Property),
    ),
    ("markup.inserted", Some(Token::Inserted)),
    ("markup.deleted", Some(Token::Deleted)),
];

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

// Tokens ride through syntect's theme machinery as fake colors: red is the index + 1.
static THEME: LazyLock<Theme> = LazyLock::new(|| Theme {
    settings: ThemeSettings {
        foreground: Some(encode(None)),
        ..ThemeSettings::default()
    },
    scopes: SELECTORS
        .iter()
        .map(|(selector, token)| ThemeItem {
            scope: selector
                .parse::<ScopeSelectors>()
                .expect("valid scope selector"),
            style: StyleModifier {
                foreground: Some(encode(*token)),
                background: None,
                font_style: None,
            },
        })
        .collect(),
    ..Theme::default()
});

fn encode(token: Option<Token>) -> Color {
    let index = token.and_then(|t| TOKENS.iter().position(|&x| x == t));
    Color {
        r: index.map_or(0, |ix| ix as u8 + 1),
        g: 0,
        b: 0,
        a: 255,
    }
}

fn decode(color: Color) -> Option<Token> {
    TOKENS.get((color.r as usize).checked_sub(1)?).copied()
}

// Loading the syntaxes takes a moment; do it off the UI thread before the first code block.
pub fn warm_up() {
    std::thread::spawn(|| {
        LazyLock::force(&SYNTAXES);
        LazyLock::force(&THEME);
    });
}

// The languages `load_language` is done with, by their syntax's name.
static LOADED: Mutex<BTreeSet<&str>> = Mutex::new(BTreeSet::new());

// Whether code in it can be highlighted on the UI thread. One without a syntax needs no loading.
pub(crate) fn is_loaded(lang: &str) -> bool {
    let loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    find_syntax(lang).is_none_or(|syntax| loaded.contains(syntax.name.as_str()))
}

// Blocking: syntect compiles a pattern when it first gets to it, which adds up to half a second
// for TypeScript. All threads share them. `text` is for what the sample lacks, or a language
// without one.
pub fn load_language(lang: &str, text: &str) {
    let Some(syntax) = find_syntax(lang) else {
        return;
    };
    let is_it = |lang: &str| find_syntax(lang).is_some_and(|other| other.name == syntax.name);
    if let Some((_, sample)) = SAMPLES.iter().find(|(lang, _)| is_it(lang)) {
        highlight_code(lang, sample);
    }
    highlight_code(lang, text);
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    loaded.insert(&syntax.name);
}

fn find_syntax(lang: &str) -> Option<&'static SyntaxReference> {
    let lang = lang.to_ascii_lowercase();
    let token = match lang.as_str() {
        "shell" | "sh" | "zsh" | "console" | "shellscript" | "shell-session" => "bash",
        "jsonc" | "json5" => "json",
        "yml" => "yaml",
        "ps" | "ps1" | "pwsh" => "powershell",
        "golang" => "go",
        "c++" => "cpp",
        "c#" | "csharp" => "cs",
        "objc" => "objective-c",
        "text" | "txt" | "plaintext" | "plain" => return None,
        other => other,
    };
    SYNTAXES
        .find_syntax_by_token(token)
        .filter(|syntax| syntax.name != "Plain Text")
}

// `lang` is a language's name or file extension; an unknown one has no tokens.
pub fn highlight_code(lang: &str, text: &str) -> Vec<(Range<usize>, Token)> {
    CodeHighlighter::new(&lang.to_owned().into())
        .map(|mut highlighter| highlighter.highlight(text))
        .unwrap_or_default()
}

// Highlights one code block as it grows: the state after the last whole line is kept, so
// each update only reads the new lines (and the unfinished last one, from a copy).
pub(crate) struct CodeHighlighter {
    lang: SharedString,
    done: String,
    parse: ParseState,
    highlight: HighlightState,
    tokens: Vec<(Range<usize>, Token)>,
}

impl CodeHighlighter {
    pub(crate) fn new(lang: &SharedString) -> Option<Self> {
        let syntax = find_syntax(lang)?;
        let highlighter = Highlighter::new(&THEME);
        Some(Self {
            lang: lang.clone(),
            done: String::new(),
            parse: ParseState::new(syntax),
            highlight: HighlightState::new(&highlighter, ScopeStack::new()),
            tokens: Vec::new(),
        })
    }

    pub(crate) fn continues(&self, lang: &str, text: &str) -> bool {
        self.lang == lang && text.starts_with(self.done.as_str())
    }

    pub(crate) fn highlight(&mut self, text: &str) -> Vec<(Range<usize>, Token)> {
        let highlighter = Highlighter::new(&THEME);
        let mut pos = self.done.len();
        while let Some(newline) = text[pos..].find('\n') {
            let line = &text[pos..pos + newline + 1];
            highlight_line(
                &mut self.parse,
                &mut self.highlight,
                &highlighter,
                line,
                pos,
                &mut self.tokens,
            );
            pos += newline + 1;
        }
        self.done.push_str(&text[self.done.len()..pos]);

        let mut tokens = self.tokens.clone();
        if pos < text.len() {
            let line = format!("{}\n", &text[pos..]);
            highlight_line(
                &mut self.parse.clone(),
                &mut self.highlight.clone(),
                &highlighter,
                &line,
                pos,
                &mut tokens,
            );
            tokens.retain_mut(|(range, _)| {
                range.end = range.end.min(text.len());
                range.start < range.end
            });
        }
        tokens
    }
}

// Highlights a line at a time, from the state the one before ended in. Text whose lines end in
// the same state as before an edit doesn't have to be read again.
pub struct LineHighlighter {
    syntax: &'static SyntaxReference,
    highlighter: Highlighter<'static>,
}

#[derive(Clone, PartialEq)]
pub struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

impl LineHighlighter {
    pub fn new(lang: &str) -> Option<Self> {
        Some(Self {
            syntax: find_syntax(lang)?,
            highlighter: Highlighter::new(&THEME),
        })
    }

    pub fn start(&self) -> LineState {
        LineState {
            parse: ParseState::new(self.syntax),
            highlight: HighlightState::new(&self.highlighter, ScopeStack::new()),
        }
    }

    // The line comes with its newline.
    pub fn line(&self, state: &mut LineState, line: &str) -> Vec<(Range<usize>, Token)> {
        let mut tokens = Vec::new();
        highlight_line(
            &mut state.parse,
            &mut state.highlight,
            &self.highlighter,
            line,
            0,
            &mut tokens,
        );
        tokens
    }
}

fn highlight_line(
    parse: &mut ParseState,
    highlight: &mut HighlightState,
    highlighter: &Highlighter,
    line: &str,
    offset: usize,
    out: &mut Vec<(Range<usize>, Token)>,
) {
    let Ok(ops) = parse.parse_line(line, &SYNTAXES) else {
        return;
    };
    let mut at = offset;
    for (style, piece) in HighlightIterator::new(highlight, &ops, line, highlighter) {
        let range = at..at + piece.len();
        at = range.end;
        let Some(token) = decode(style.foreground) else {
            continue;
        };
        match out.last_mut() {
            Some((last, kind)) if last.end == range.start && *kind == token => last.end = range.end,
            _ => out.push((range, token)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growing_text_matches_highlighting_at_once() {
        let text = "def f(x):\n    \"\"\"doc\n    more\"\"\"\n    return x + 1  # done\n";
        let mut growing = CodeHighlighter::new(&"python".into()).unwrap();
        for (ix, _) in text.char_indices().skip(1) {
            assert!(growing.continues("python", &text[..ix]));
            growing.highlight(&text[..ix]);
        }
        let mut once = CodeHighlighter::new(&"python".into()).unwrap();
        assert_eq!(growing.highlight(text), once.highlight(text));
    }

    #[test]
    fn every_sample_is_in_a_known_language() {
        for (lang, code) in SAMPLES {
            assert!(!highlight_code(lang, code).is_empty(), "{lang}");
        }
    }
}
