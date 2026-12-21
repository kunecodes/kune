use std::{
    ops::Range,
    sync::{Arc, LazyLock},
};

use alacritty_terminal::{
    index::{Column, Line, Point as Cell},
    term::{cell, cell::Flags, color::Colors},
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{
    App, Bounds, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, Hsla, Pixels, Point,
    ShapedLine, SharedString, TextAlign, TextRun, UnderlineStyle, Window, fill, point, px, size,
};
use ui::MONOSPACE;

use crate::{
    boxes,
    emulator::Emulator,
    links::Link,
    palette::{Palette, dim, is_ansi},
};

// Of the font's size.
const LINE_HEIGHT: f32 = 1.4;

static FEATURES: LazyLock<FontFeatures> =
    LazyLock::new(|| FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)])));

// Prompts are often made for one of these; the icons in them are nowhere else.
static FALLBACKS: LazyLock<FontFallbacks> = LazyLock::new(|| {
    let families = [
        "Symbols Nerd Font Mono",
        "Symbols Nerd Font",
        "JetBrainsMono Nerd Font Mono",
        "JetBrainsMono Nerd Font",
        "CaskaydiaCove Nerd Font Mono",
        "CaskaydiaCove Nerd Font",
        "FiraCode Nerd Font Mono",
        "FiraCode Nerd Font",
        "Hack Nerd Font Mono",
        "Hack Nerd Font",
        "MesloLGS NF",
    ];
    FontFallbacks::from_fonts(families.map(String::from).to_vec())
});

fn font(flags: Flags) -> Font {
    Font {
        family: MONOSPACE.into(),
        features: FEATURES.clone(),
        fallbacks: Some(FALLBACKS.clone()),
        weight: match flags.contains(Flags::BOLD) {
            true => FontWeight::BOLD,
            false => FontWeight::NORMAL,
        },
        style: match flags.contains(Flags::ITALIC) {
            true => FontStyle::Italic,
            false => FontStyle::Normal,
        },
    }
}

// The size of a cell. The width is the font's own advance, however fractional: rounded, a line
// of text would drift away from its cells.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Metrics {
    pub width: Pixels,
    pub height: Pixels,
    font_size: Pixels,
    // From the top of a cell.
    baseline: Pixels,
}

impl Metrics {
    pub fn new(font_size: Pixels, window: &Window) -> Self {
        let text = window.text_system();
        let id = text.resolve_font(&font(Flags::empty()));
        let ascent = text.ascent(id, font_size);
        // Negative here, though a shaped line's isn't.
        let descent = text.descent(id, font_size).abs();
        let height = (font_size * LINE_HEIGHT).round();
        Self {
            width: (text.ch_advance(id, font_size)).unwrap_or(font_size * 0.6),
            height,
            font_size,
            baseline: (height - ascent - descent) / 2. + ascent,
        }
    }

    pub fn origin(&self, row: usize, column: usize) -> Point<Pixels> {
        point(self.width * column as f32, self.height * row as f32)
    }

    fn area(&self, row: usize, columns: Range<usize>) -> Bounds<Pixels> {
        let width = self.width * columns.len() as f32;
        Bounds::new(self.origin(row, columns.start), size(width, self.height))
    }
}

pub(crate) struct Cursor {
    pub shown: bool,
    pub focused: bool,
    pub blink_off: bool,
    // What an IME is composing, shown at the cursor.
    pub composing: Option<SharedString>,
}

// Everything on screen, placed from the grid's top left corner.
#[derive(Default)]
pub(crate) struct Frame {
    background: Option<Hsla>,
    fills: Vec<(Bounds<Pixels>, Hsla)>,
    selection: Vec<Bounds<Pixels>>,
    selection_color: Hsla,
    cursor: Option<(Bounds<Pixels>, CursorShape, Hsla)>,
    text: Vec<(Point<Pixels>, ShapedLine)>,
    drawn: Vec<(char, Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, Pixels, Decoration, Hsla)>,
    pub cursor_bounds: Bounds<Pixels>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Decoration {
    Line,
    Double,
    Curly,
    Dotted,
    Dashed,
    Strike,
}

// Letters the font has, which can share a line without one of them pushing the others along.
struct Batch<'a> {
    metrics: &'a Metrics,
    row: usize,
    column: usize,
    end: usize,
    text: String,
    runs: Vec<TextRun>,
}

impl Batch<'_> {
    fn push(&mut self, column: usize, c: char, flags: Flags, color: Hsla) {
        if self.text.is_empty() {
            self.column = column;
            self.end = column;
        }
        let gap = column - self.end;
        self.text.extend(std::iter::repeat_n(' ', gap));
        self.text.push(c);
        self.end = column + 1;
        add_run(&mut self.runs, gap + c.len_utf8(), font(flags), color);
    }

    fn finish(&mut self, frame: &mut Frame, window: &Window) {
        if self.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        let runs = std::mem::take(&mut self.runs);
        let line = shape(text, &runs, Some(self.metrics.width), self.metrics, window);
        let origin = self.metrics.origin(self.row, self.column);
        frame
            .text
            .push((aligned(origin, &line, self.metrics), line));
    }
}

fn add_run(runs: &mut Vec<TextRun>, len: usize, font: Font, color: Hsla) {
    match runs.last_mut() {
        Some(last) if last.color == color && last.font == font => last.len += len,
        _ => runs.push(TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }),
    }
}

fn shape(
    text: String,
    runs: &[TextRun],
    width: Option<Pixels>,
    metrics: &Metrics,
    window: &Window,
) -> ShapedLine {
    (window.text_system()).shape_line(text.into(), metrics.font_size, runs, width)
}

// A line centers itself by its own font's height, which differs for a fallback's.
fn aligned(origin: Point<Pixels>, line: &ShapedLine, metrics: &Metrics) -> Point<Pixels> {
    let baseline = (metrics.height - line.ascent - line.descent) / 2. + line.ascent;
    point(origin.x, origin.y + metrics.baseline - baseline)
}

struct Look {
    text: Hsla,
    fill: Option<Hsla>,
}

fn look(cell: &cell::Cell, palette: &Palette, set: &Colors) -> Look {
    let mut text = palette.resolve(cell.fg, set);
    if cell.flags.contains(Flags::DIM) {
        text = dim(text);
    }
    let default = cell.bg == Color::Named(NamedColor::Background);
    let inverse = cell.flags.contains(Flags::INVERSE);
    let fill = palette.resolve(cell.bg, set);
    let mut look = Look {
        text,
        fill: (!default).then_some(fill),
    };
    if inverse {
        look = Look {
            text: fill,
            fill: Some(text),
        };
    }
    // Drawn characters are made to match a color next to them, and text in the very color
    // it's on is meant to be hidden.
    if let Some(fill) = look.fill
        && is_ansi(if inverse { cell.fg } else { cell.bg })
        && !boxes::is_drawn(cell.c)
        && cell.fg != cell.bg
    {
        look.text = palette.readable(look.text, fill);
    }
    if cell.flags.contains(Flags::HIDDEN) {
        look.text = look.text.opacity(0.);
    }
    look
}

fn decoration(flags: Flags) -> Option<Decoration> {
    let decorations = [
        (Flags::UNDERLINE, Decoration::Line),
        (Flags::DOUBLE_UNDERLINE, Decoration::Double),
        (Flags::UNDERCURL, Decoration::Curly),
        (Flags::DOTTED_UNDERLINE, Decoration::Dotted),
        (Flags::DASHED_UNDERLINE, Decoration::Dashed),
    ];
    let found = (decorations.into_iter()).find(|(flag, _)| flags.contains(*flag));
    found.map(|(_, decoration)| decoration)
}

impl Frame {
    pub fn new(
        emulator: &Emulator,
        palette: &Palette,
        metrics: &Metrics,
        cursor: Cursor,
        link: Option<&Link>,
        window: &Window,
    ) -> Self {
        let term = emulator.term();
        let content = term.renderable_content();
        let set = content.colors;
        let offset = content.display_offset;
        let size = emulator.size();
        let (rows, columns) = (usize::from(size.rows), usize::from(size.cols));
        let mut frame = Self {
            background: set[NamedColor::Background]
                .map(|_| palette.indexed(NamedColor::Background as usize, set)),
            selection_color: palette.selection,
            ..Self::default()
        };

        let at = content.cursor.point;
        let row = (at.line.0 + offset as i32) as usize;
        let wide = term.grid()[at].flags.contains(Flags::WIDE_CHAR);
        let cursor_area = metrics.area(row, at.column.0..at.column.0 + 1 + usize::from(wide));
        frame.cursor_bounds = cursor_area;
        let composing = cursor.composing.filter(|text| !text.is_empty());
        let shape_of_cursor = match content.cursor.shape {
            _ if !cursor.shown || row >= rows || composing.is_some() => CursorShape::Hidden,
            CursorShape::Hidden => CursorShape::Hidden,
            _ if !cursor.focused => CursorShape::HollowBlock,
            _ if cursor.blink_off => CursorShape::Hidden,
            shape => shape,
        };
        if shape_of_cursor != CursorShape::Hidden {
            let color = palette.indexed(NamedColor::Cursor as usize, set);
            frame.cursor = Some((cursor_area, shape_of_cursor, color));
        }

        for row in 0..rows {
            let line = Line(row as i32 - offset as i32);
            let cells = &term.grid()[line];
            let mut batch = Batch {
                metrics,
                row,
                column: 0,
                end: 0,
                text: String::new(),
                runs: Vec::new(),
            };
            for column in 0..columns {
                let cell = &cells[Column(column)];
                let flags = cell.flags;
                let mut look = look(cell, palette, set);
                if let Some(color) = look.fill {
                    frame.fill(metrics.area(row, column..column + 1), color);
                }
                // Its character and what goes with it are the first cell's.
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let here = Cell::new(line, Column(column));
                if shape_of_cursor == CursorShape::Block && here == at {
                    look.text = look.fill.unwrap_or(palette.background);
                }
                let width = 1 + usize::from(flags.contains(Flags::WIDE_CHAR));
                let area = metrics.area(row, column..column + width);
                let linked = link.is_some_and(|link| link.contains(here));
                let line = match linked {
                    true => Some(Decoration::Line),
                    false => decoration(flags),
                };
                if let Some(line) = line {
                    let color = (cell.underline_color())
                        .map_or(look.text, |color| palette.resolve(color, set));
                    frame.line(area, line, color);
                }
                if flags.contains(Flags::STRIKEOUT) {
                    frame.line(area, Decoration::Strike, look.text);
                }

                let c = cell.c;
                if c.is_whitespace() || c.is_control() {
                    continue;
                }
                if boxes::is_drawn(c) {
                    frame.drawn.push((c, area, look.text));
                } else if c < '\u{250}' && width == 1 && cell.zerowidth().is_none() {
                    batch.push(column, c, flags, look.text);
                } else {
                    let mut text = String::from(c);
                    text.extend(cell.zerowidth().into_iter().flatten());
                    let mut runs = Vec::new();
                    add_run(&mut runs, text.len(), font(flags), look.text);
                    let line = shape(text, &runs, None, metrics, window);
                    // Symbols from a wider font sit in the middle of their cell.
                    let spare = area.size.width - line.width;
                    let origin = area.origin + point(spare / 2., px(0.));
                    frame.text.push((aligned(origin, &line, metrics), line));
                }
            }
            batch.finish(&mut frame, window);

            if let Some(range) = content.selection {
                let mut selected = (0..columns)
                    .filter(|column| range.contains(Cell::new(line, Column(*column))))
                    .map(|column| (column, column + 1));
                if let Some(first) = selected.next() {
                    let (_, end) = selected.next_back().unwrap_or(first);
                    frame.selection.push(metrics.area(row, first.0..end));
                }
            }
        }

        if let Some(text) = composing.filter(|_| row < rows) {
            let mut runs = Vec::new();
            add_run(&mut runs, text.len(), font(Flags::empty()), palette.text);
            let line = shape(text.into(), &runs, None, metrics, window);
            let area = Bounds::new(cursor_area.origin, size_of(&line, metrics));
            frame.fills.push((area, palette.background));
            frame.line(area, Decoration::Line, palette.text);
            frame.cursor_bounds = area;
            frame
                .text
                .push((aligned(area.origin, &line, metrics), line));
        }
        frame
    }

    fn fill(&mut self, area: Bounds<Pixels>, color: Hsla) {
        if let Some((last, last_color)) = self.fills.last_mut()
            && *last_color == color
            && last.top() == area.top()
            && (last.right() - area.left()).abs() < px(0.01)
        {
            last.size.width = area.right() - last.left();
        } else {
            self.fills.push((area, color));
        }
    }

    fn line(&mut self, area: Bounds<Pixels>, decoration: Decoration, color: Hsla) {
        if let Some((from, width, last, last_color)) = self.lines.last_mut()
            && (*last, *last_color, from.y) == (decoration, color, area.top())
            && (from.x + *width - area.left()).abs() < px(0.01)
        {
            *width = area.right() - from.x;
        } else {
            let line = (area.origin, area.size.width, decoration, color);
            self.lines.push(line);
        }
    }

    pub fn paint(
        self,
        bounds: Bounds<Pixels>,
        origin: Point<Pixels>,
        metrics: &Metrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(color) = self.background {
            window.paint_quad(fill(bounds, color));
        }
        for (area, color) in self.fills {
            window.paint_quad(fill(area + origin, color));
        }
        for area in self.selection {
            window.paint_quad(fill(area + origin, self.selection_color));
        }
        if let Some((area, shape, color)) = self.cursor {
            paint_cursor(area + origin, shape, color, window);
        }
        for (c, area, color) in self.drawn {
            boxes::paint(c, area + origin, color, window);
        }
        for (at, line) in self.text {
            line.paint(
                origin + at,
                metrics.height,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .ok();
        }
        for (at, width, decoration, color) in self.lines {
            paint_line(origin + at, width, decoration, color, metrics, window);
        }
    }
}

fn size_of(line: &ShapedLine, metrics: &Metrics) -> gpui::Size<Pixels> {
    size(line.width, metrics.height)
}

fn paint_cursor(area: Bounds<Pixels>, shape: CursorShape, color: Hsla, window: &mut Window) {
    let thin = px(2.);
    let area = match shape {
        CursorShape::Block => area,
        CursorShape::Beam => Bounds::new(area.origin, size(thin, area.size.height)),
        CursorShape::Underline => Bounds::new(
            point(area.left(), area.bottom() - thin),
            size(area.size.width, thin),
        ),
        CursorShape::HollowBlock => {
            let outline = fill(area, gpui::transparent_black());
            window.paint_quad(outline.border_widths(px(1.)).border_color(color));
            return;
        }
        CursorShape::Hidden => return,
    };
    window.paint_quad(fill(area, color));
}

fn paint_line(
    at: Point<Pixels>,
    width: Pixels,
    decoration: Decoration,
    color: Hsla,
    metrics: &Metrics,
    window: &mut Window,
) {
    let thin = px(1.);
    let below = at.y + metrics.baseline + px(2.);
    let mut rect = |x: Pixels, y: Pixels, width: Pixels| {
        window.paint_quad(fill(Bounds::new(point(x, y), size(width, thin)), color));
    };
    let mut pieces = |on: Pixels, off: Pixels| {
        let mut x = px(0.);
        while x < width {
            rect(at.x + x, below, on.min(width - x));
            x += on + off;
        }
    };
    match decoration {
        Decoration::Line => rect(at.x, below, width),
        Decoration::Double => {
            rect(at.x, below, width);
            rect(at.x, below + px(2.), width);
        }
        Decoration::Dotted => pieces(px(1.), px(2.)),
        Decoration::Dashed => pieces(px(4.), px(2.)),
        Decoration::Strike => rect(at.x, at.y + metrics.baseline - px(4.), width),
        Decoration::Curly => {
            let style = UnderlineStyle {
                thickness: thin,
                color: Some(color),
                wavy: true,
            };
            window.paint_underline(point(at.x, below - px(1.)), width, &style);
        }
    }
}
