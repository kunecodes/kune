use std::{cell::RefCell, mem, rc::Rc, time::Instant};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, TermMode, color::Colors},
    vte::ansi::{CursorStyle, Processor, Rgb},
};
use protocol::TerminalSize;

const SCROLLBACK: usize = 10_000;

#[derive(Clone, Default)]
pub(crate) struct Events(Rc<RefCell<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

struct Size(TerminalSize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.0.rows.into()
    }

    fn columns(&self) -> usize {
        self.0.cols.into()
    }
}

// What the output asks of the view.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Signal {
    Reply(String),
    Title(Option<String>),
    Copy(String),
}

fn config(cursor: CursorStyle) -> Config {
    Config {
        scrolling_history: SCROLLBACK,
        default_cursor_style: cursor,
        ..Config::default()
    }
}

// The screen and its scrollback: output goes in, a grid of cells comes out.
pub(crate) struct Emulator {
    term: Term<Events>,
    parser: Processor,
    events: Events,
    cursor: CursorStyle,
    // The output being read was already answered, see `TerminalEvent::Output`.
    replay: bool,
}

impl Emulator {
    pub fn new(size: TerminalSize, cursor: CursorStyle) -> Self {
        let events = Events::default();
        Self {
            term: Term::new(config(cursor), &Size(size), events.clone()),
            parser: Processor::new(),
            events,
            cursor,
            replay: false,
        }
    }

    pub fn term(&self) -> &Term<Events> {
        &self.term
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn size(&self) -> TerminalSize {
        TerminalSize {
            cols: self.term.columns() as u16,
            rows: self.term.screen_lines() as u16,
        }
    }

    pub fn resize(&mut self, size: TerminalSize) {
        self.term.resize(Size(size));
    }

    // The one to show unless a program asks for its own.
    pub fn set_cursor(&mut self, cursor: CursorStyle) {
        if self.cursor != cursor {
            self.cursor = cursor;
            self.term.set_options(config(cursor));
        }
    }

    pub fn feed(&mut self, bytes: &[u8], replay: bool) {
        self.replay = replay;
        self.parser.advance(&mut self.term, bytes);
    }

    // A program can hold back what it draws until it's done (mode 2026). By this time it shows
    // regardless: call `flush`.
    pub fn held_until(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    pub fn flush(&mut self) {
        self.parser.stop_sync(&mut self.term);
    }

    pub fn signals(
        &mut self,
        cell: (u16, u16),
        color: impl Fn(usize, &Colors) -> Rgb,
    ) -> Vec<Signal> {
        let events = mem::take(&mut *self.events.0.borrow_mut());
        let size = self.size();
        let window = WindowSize {
            num_lines: size.rows,
            num_cols: size.cols,
            cell_width: cell.0,
            cell_height: cell.1,
        };
        let signals = events.into_iter().filter_map(|event| match event {
            Event::Title(title) => Some(Signal::Title(Some(title))),
            Event::ResetTitle => Some(Signal::Title(None)),
            _ if self.replay => None,
            Event::PtyWrite(text) => Some(Signal::Reply(text)),
            Event::ColorRequest(index, reply) => {
                Some(Signal::Reply(reply(color(index, self.term.colors()))))
            }
            Event::TextAreaSizeRequest(reply) => Some(Signal::Reply(reply(window))),
            Event::ClipboardStore(_, text) => Some(Signal::Copy(text)),
            _ => None,
        });
        signals.collect()
    }

    // Lines of scrollback below the ones on screen; 0 follows the output.
    pub fn offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to(&mut self, offset: usize) {
        self.scroll(offset as i32 - self.offset() as i32);
    }

    pub fn clear_scrollback(&mut self) {
        self.term.selection = None;
        self.term.grid_mut().clear_history();
    }

    pub fn select(&mut self, kind: SelectionType, at: Point, side: Side) {
        self.term.selection = Some(Selection::new(kind, at, side));
    }

    pub fn extend_selection(&mut self, to: Point, side: Side) {
        if let Some(selection) = &mut self.term.selection {
            selection.update(to, side);
        }
    }

    pub fn select_all(&mut self) {
        let start = Point::new(self.term.topmost_line(), 0.into());
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        self.select(SelectionType::Simple, start, Side::Left);
        self.extend_selection(end, Side::Right);
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        let text = self.term.selection_to_string()?;
        (!text.is_empty()).then_some(text)
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        self.term
            .bounds_to_string(Point::new(self.term.topmost_line(), 0.into()), end)
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::vte::ansi::CursorShape;

    use super::*;

    fn emulator() -> Emulator {
        Emulator::new(TerminalSize { cols: 20, rows: 4 }, CursorStyle::default())
    }

    #[test]
    fn a_programs_cursor_goes_before_the_users() {
        let style = |shape| CursorStyle {
            shape,
            blinking: true,
        };
        let mut emulator = emulator();
        emulator.set_cursor(style(CursorShape::Beam));
        assert_eq!(emulator.term().cursor_style(), style(CursorShape::Beam));
        emulator.feed(b"\x1b[3 q", false);
        emulator.set_cursor(style(CursorShape::Block));
        assert_eq!(
            emulator.term().cursor_style(),
            style(CursorShape::Underline)
        );
        emulator.feed(b"\x1b[0 q", false);
        assert_eq!(emulator.term().cursor_style(), style(CursorShape::Block));
    }

    fn signals(emulator: &mut Emulator) -> Vec<Signal> {
        emulator.signals((8, 18), |_, _| Rgb { r: 1, g: 2, b: 3 })
    }

    #[test]
    fn answers_only_what_is_new() {
        let mut emulator = emulator();
        emulator.feed(b"hi\x1b[6n\x1b]11;?\x07\x1b]2;vim\x07", false);
        assert_eq!(
            signals(&mut emulator),
            [
                Signal::Reply("\x1b[1;3R".into()),
                Signal::Reply("\x1b]11;rgb:0101/0202/0303\x07".into()),
                Signal::Title(Some("vim".into())),
            ]
        );
        emulator.feed(b"\x1b[6n\x1b]2;top\x07", true);
        assert_eq!(signals(&mut emulator), [Signal::Title(Some("top".into()))]);
    }

    #[test]
    fn copies_but_never_hands_over_the_clipboard() {
        let mut emulator = emulator();
        emulator.feed(b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07", false);
        assert_eq!(signals(&mut emulator), [Signal::Copy("hi".into())]);
    }

    #[test]
    fn held_output_shows_after_a_flush() {
        let mut emulator = emulator();
        emulator.feed(b"\x1b[?2026hhidden", false);
        assert!(emulator.held_until().is_some());
        assert_eq!(emulator.text().trim(), "");
        emulator.flush();
        assert!(emulator.held_until().is_none());
        assert_eq!(emulator.text().trim(), "hidden");
    }

    #[test]
    fn scrolls_and_selects_the_scrollback() {
        let mut emulator = emulator();
        emulator.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6", false);
        assert_eq!(emulator.offset(), 0);
        emulator.scroll(5);
        assert_eq!(emulator.offset(), 2);
        emulator.scroll_to(1);
        assert_eq!(emulator.offset(), 1);
        emulator.select_all();
        assert_eq!(emulator.selected_text().unwrap(), "1\n2\n3\n4\n5\n6");
        emulator.clear_scrollback();
        assert_eq!(emulator.offset(), 0);
        assert_eq!(emulator.text(), "3\n4\n5\n6");
        assert_eq!(emulator.selected_text(), None);
    }
}
