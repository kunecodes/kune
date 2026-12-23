use std::{
    cell::RefCell,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, HighlightStyle, SharedString, Task, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, RopeExt,
};
use markdown::{LineHighlighter, LineState, Token};
use theme::SyntaxColors;

const CHUNK: usize = 1_000;
// Parsed right on the keystroke; the rest follows in the background.
const SYNC_ROWS: usize = 60;
const SYNC_TIME: Duration = Duration::from_millis(2);
// Longer ones, as in minified files, take too long to read and stay plain.
const MAX_LINE: usize = 10_000;

pub struct ThemeStyles(pub SyntaxColors);

impl HighlightStyleResolver for ThemeStyles {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let token = (Token::ALL.iter()).find(|token| token.name() == name)?;
        Some(markdown::token_style(*token, &self.0))
    }
}

#[derive(Clone)]
struct Row {
    tokens: Arc<[(Range<usize>, Token)]>,
    after: Arc<LineState>,
}

// Rows before `done` are right. Those from there to `old_end` are what was right before the
// last edit: still shown, and right again once a row from `resync` on ends in the state it
// ended in before.
#[derive(Default)]
struct Rows {
    text: Rope,
    rows: Vec<Option<Row>>,
    done: usize,
    old_end: usize,
    resync: usize,
    generation: u64,
}

impl Rows {
    fn reset(&mut self, text: &Rope) {
        self.text = text.clone();
        self.rows = vec![None; text.lines_len()];
        (self.done, self.old_end, self.resync) = (0, 0, 0);
        self.generation += 1;
    }

    fn edit(&mut self, edit: &InputEdit, text: &Rope) {
        self.text = text.clone();
        self.generation += 1;
        let start = edit.start_position.row;
        let old = edit.old_end_position.row;
        let new = edit.new_end_position.row;
        if old >= self.rows.len() || start > old {
            return self.reset(text);
        }
        self.rows
            .splice(start..old, std::iter::repeat_n(None, new - start));
        let shift = |row: usize| row + new - old;
        if start < self.done {
            self.old_end = if old < self.done { shift(self.done) } else { 0 };
            self.done = start;
            self.resync = new;
        } else if old < self.old_end {
            self.old_end = shift(self.old_end);
            self.resync = if self.resync > old {
                shift(self.resync)
            } else {
                new
            };
        } else {
            self.old_end = self.old_end.min(start);
        }
        if self.rows.len() != text.lines_len() {
            self.reset(text);
        }
    }

    // Whether there's more to do.
    fn push(&mut self, rows: Vec<Row>) -> bool {
        for row in rows {
            let ix = self.done;
            let same = (self.resync..self.old_end).contains(&ix)
                && (self.rows[ix].as_ref()).is_some_and(|old| old.after == row.after);
            self.rows[ix] = Some(row);
            self.done += 1;
            if same {
                self.done = self.old_end;
                break;
            }
        }
        self.done < self.rows.len()
    }

    fn before(&self, engine: &LineHighlighter) -> Arc<LineState> {
        match self.done.checked_sub(1) {
            Some(ix) => (self.rows[ix].as_ref()).map(|row| row.after.clone()),
            None => None,
        }
        .unwrap_or_else(|| Arc::new(engine.start()))
    }
}

fn parse(
    engine: &LineHighlighter,
    text: &Rope,
    from: usize,
    count: usize,
    mut before: Arc<LineState>,
) -> Vec<Row> {
    let end = (from + count).min(text.lines_len());
    let mut line = String::new();
    (from..end)
        .map(|row| {
            let slice = text.slice_line(row);
            if slice.len() > MAX_LINE {
                return Row {
                    tokens: Arc::default(),
                    after: before.clone(),
                };
            }
            line.clear();
            for chunk in slice.chunks() {
                line.push_str(chunk);
            }
            line.push('\n');
            let mut state = LineState::clone(&before);
            let tokens = engine.line(&mut state, &line).into();
            if state != *before {
                before = Arc::new(state);
            }
            Row {
                tokens,
                after: before.clone(),
            }
        })
        .collect()
}

pub struct SyntaxHighlighter {
    language: SharedString,
    engine: Arc<LineHighlighter>,
    rows: Rc<RefCell<Rows>>,
    task: Option<Task<()>>,
}

impl SyntaxHighlighter {
    pub fn new(language: &str) -> Option<Self> {
        Some(Self {
            language: language.to_owned().into(),
            engine: Arc::new(LineHighlighter::new(language)?),
            rows: Rc::default(),
            task: None,
        })
    }

    pub fn factory() -> InputHighlighterFactory {
        Rc::new(|language| Some(Box::new(Self::new(language)?) as _))
    }

    fn parse_now(&mut self, count: usize) -> bool {
        let mut rows = self.rows.borrow_mut();
        // One at a time: usually the first row already ends as it did before.
        let started = Instant::now();
        (0..count).all(|_| {
            if started.elapsed() > SYNC_TIME {
                return true;
            }
            let before = rows.before(&self.engine);
            let parsed = parse(&self.engine, &rows.text, rows.done, 1, before);
            rows.push(parsed)
        })
    }

    fn parse_rest(&mut self, cx: &mut Context<EditorState>) {
        let (rows, engine) = (self.rows.clone(), self.engine.clone());
        self.task = Some(cx.spawn(async move |editor, cx| {
            loop {
                let (generation, text, from, before) = {
                    let rows = rows.borrow();
                    let before = rows.before(&engine);
                    (rows.generation, rows.text.clone(), rows.done, before)
                };
                let parser = engine.clone();
                let parsed = cx
                    .background_spawn(async move { parse(&parser, &text, from, CHUNK, before) })
                    .await;
                let more = {
                    let mut rows = rows.borrow_mut();
                    rows.generation == generation && rows.push(parsed)
                };
                if editor.update(cx, |_, cx| cx.notify()).is_err() || !more {
                    break;
                }
            }
        }));
    }
}

impl InputHighlighter for SyntaxHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        {
            let mut rows = self.rows.borrow_mut();
            match edit {
                Some(edit) if !rows.rows.is_empty() => rows.edit(&edit, text),
                _ => rows.reset(text),
            }
        }
        // Dropping the last task stops it: it works on the text from before.
        self.task = None;
        if self.parse_now(SYNC_ROWS) {
            self.parse_rest(cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let rows = self.rows.borrow();
        let end = range.end.min(rows.text.len());
        let mut at = range.start;
        let mut out = Vec::new();
        let first = rows.text.offset_to_point(range.start.min(end)).row;
        for (ix, row) in rows.rows.iter().enumerate().skip(first) {
            let start = rows.text.line_start_offset(ix);
            if start >= end {
                break;
            }
            let line_end = rows.text.line_end_offset(ix).min(end);
            for (token_range, token) in row.iter().flat_map(|row| row.tokens.iter()) {
                let token_start = (start + token_range.start).max(at);
                let token_end = (start + token_range.end).min(line_end);
                if token_start >= token_end {
                    continue;
                }
                if token_start > at {
                    out.push((at..token_start, HighlightStyle::default()));
                }
                let style = resolver.style(token.name()).unwrap_or_default();
                out.push((token_start..token_end, style));
                at = token_end;
            }
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_base::input::Point;

    fn finish(engine: &LineHighlighter, rows: &mut Rows) {
        while rows.done < rows.rows.len() {
            let before = rows.before(engine);
            let parsed = parse(engine, &rows.text, rows.done, 7, before);
            rows.push(parsed);
        }
    }

    fn tokens(rows: &Rows) -> Vec<Vec<(Range<usize>, Token)>> {
        (rows.rows.iter())
            .map(|row| row.as_ref().unwrap().tokens.to_vec())
            .collect()
    }

    fn point(text: &Rope, offset: usize) -> Point {
        text.offset_to_point(offset)
    }

    #[test]
    fn very_long_lines_stay_plain() {
        let engine = LineHighlighter::new("rust").unwrap();
        let long = "let a = 1; ".repeat(MAX_LINE / 11 + 1);
        let mut rows = Rows::default();
        rows.reset(&Rope::from(format!("{long}\nlet b = 2;\n")));
        finish(&engine, &mut rows);
        let tokens = tokens(&rows);
        assert!(tokens[0].is_empty());
        assert!(!tokens[1].is_empty());
    }

    // Random edits, some landing while the last one is still being worked off: the tokens have
    // to end up the same as highlighting the text from scratch.
    #[test]
    fn edits_match_highlighting_from_scratch() {
        let engine = LineHighlighter::new("rust").unwrap();
        let mut text = Rope::from(include_str!("highlighter.rs"));
        let mut rows = Rows::default();
        rows.reset(&text);
        finish(&engine, &mut rows);
        let inserts = [
            "/*",
            "*/",
            "\"",
            "\n",
            "x",
            "r#\"\n",
            "\"#",
            "// a\nfn b() {}\n",
            "",
        ];
        let mut seed = 7u64;
        let mut random = |max: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % max.max(1)
        };
        for step in 0..400 {
            let start = random(text.len());
            let old_end = (start + random(90)).min(text.len());
            if !text.is_char_boundary(start) || !text.is_char_boundary(old_end) {
                continue;
            }
            let insert = inserts[random(inserts.len())];
            let (start_position, old_end_position) = (point(&text, start), point(&text, old_end));
            text.remove(start..old_end);
            text.insert(start, insert);
            let new_end = start + insert.len();
            let edit = InputEdit {
                start_byte: start,
                old_end_byte: old_end,
                new_end_byte: new_end,
                start_position,
                old_end_position,
                new_end_position: point(&text, new_end),
            };
            rows.edit(&edit, &text);
            if random(3) == 0 {
                let before = rows.before(&engine);
                let parsed = parse(&engine, &rows.text, rows.done, random(20), before);
                rows.push(parsed);
                continue;
            }
            finish(&engine, &mut rows);
            let mut fresh = Rows::default();
            fresh.reset(&text);
            finish(&engine, &mut fresh);
            assert_eq!(tokens(&rows), tokens(&fresh), "after edit {step}");
        }
    }
}
