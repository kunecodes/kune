use std::{
    ops::Range,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point as Cell, Side},
    selection::SelectionType,
    term::TermMode,
    vte::ansi::{CursorShape, CursorStyle as CursorLook},
};
use client::{Client, ClientError, ConnectionStatus, Terminal, TerminalEvent};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, ScrollEvent, SharedString, Styled, Subscription, Task,
    UTF16Selection, Window, canvas, div, point, px,
};
use protocol::{ErrorCode, FileRoot, HostPath, TerminalSize};
use settings::{Settings, TerminalCursor};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, Color, ContextMenu, Menu, MenuItem, ScrollArea, Scrollbar,
    Text, TextSize, keys_text,
};

use crate::{
    CONTEXT, Clear, Close, Copy, Paste,
    emulator::{Emulator, Signal},
    grid::{Cursor, Frame, Metrics},
    keys,
    links::{self, Link},
    mouse::{self, Action},
    palette::Palette,
};

const PADDING: Pixels = px(10.);
const BLINK_INTERVAL: Duration = Duration::from_millis(530);
// While a panel is being resized, so the shell doesn't redraw for every pixel.
const RESIZE_DELAY: Duration = Duration::from_millis(60);
const DRAG_SCROLL_INTERVAL: Duration = Duration::from_millis(40);

pub enum TerminalViewEvent {
    TitleChanged,
    FolderChanged,
    // The shell ended without an error, as it does after `exit`.
    Exited,
    CloseRequested,
}

// A shell on `client`'s host, drawn and typed into. It starts once the view is first laid out,
// when its size is known, and closes with the view.
pub struct TerminalView {
    client: Client,
    root: Option<FileRoot>,
    // The one the shell is in, or was when it ended.
    folder: Option<HostPath>,
    terminal: Option<Entity<Terminal>>,
    emulator: Emulator,
    ended: Option<Ended>,
    title: Option<SharedString>,
    focus_handle: FocusHandle,
    metrics: Option<Metrics>,
    // Where the grid's first cell is.
    origin: Point<Pixels>,
    scroll: ScrollArea,
    // What `scroll` was last set to, to tell when the scrollbar moved it.
    shown_offset: usize,
    // Part of a line left over from the last wheel event.
    wheel: Pixels,
    selecting: bool,
    // The button a program is being sent the drags of.
    reporting: Option<MouseButton>,
    reported: Option<(usize, usize)>,
    pointer: Point<Pixels>,
    link: Option<Link>,
    pressed_link: Option<Link>,
    composing: Option<String>,
    cursor_bounds: Bounds<Pixels>,
    blink_off: bool,
    blink: Option<Task<()>>,
    resize: Option<(TerminalSize, Task<()>)>,
    flush: Option<Task<()>>,
    drag_scroll: Option<Task<()>>,
    terminal_events: Option<Subscription>,
    _subscriptions: [Subscription; 4],
}

enum Ended {
    // Without a code its host lost it.
    Exited(Option<u32>),
    Failed(ClientError),
}

fn cursor_look(cx: &App) -> CursorLook {
    let settings = cx.settings();
    CursorLook {
        shape: match settings.terminal_cursor {
            TerminalCursor::Block => CursorShape::Block,
            TerminalCursor::Bar => CursorShape::Beam,
            TerminalCursor::Underline => CursorShape::Underline,
        },
        blinking: settings.terminal_cursor_blink,
    }
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TerminalView {
    // In `folder` if it's still there, or else in `root`, the host's home folder without one.
    pub fn new(
        client: Client,
        root: Option<FileRoot>,
        folder: Option<HostPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let subscriptions = [
            cx.on_focus(&focus_handle, window, Self::focus_changed),
            cx.on_blur(&focus_handle, window, Self::focus_changed),
            cx.observe_window_activation(window, |this, window, cx| {
                if this.focus_handle.is_focused(window) {
                    this.focus_changed(window, cx);
                }
            }),
            cx.observe(&client.status(), |_, _, cx| cx.notify()),
        ];
        Self {
            client,
            root,
            folder,
            terminal: None,
            emulator: Emulator::new(TerminalSize { cols: 80, rows: 24 }, cursor_look(cx)),
            ended: None,
            title: None,
            focus_handle,
            metrics: None,
            origin: Point::default(),
            scroll: ScrollArea::default(),
            shown_offset: 0,
            wheel: px(0.),
            selecting: false,
            reporting: None,
            reported: None,
            pointer: Point::default(),
            link: None,
            pressed_link: None,
            composing: None,
            cursor_bounds: Bounds::default(),
            blink_off: false,
            blink: None,
            resize: None,
            flush: None,
            drag_scroll: None,
            terminal_events: None,
            _subscriptions: subscriptions,
        }
    }

    // What the program calls itself, if it says.
    pub fn title(&self) -> Option<&SharedString> {
        self.title.as_ref()
    }

    pub fn folder(&self) -> Option<&HostPath> {
        self.folder.as_ref()
    }

    fn start(&mut self, size: TerminalSize, cx: &mut Context<Self>) {
        self.emulator = Emulator::new(size, cursor_look(cx));
        let terminal = (self.client).open_terminal(self.root, self.folder.clone(), size, cx);
        self.terminal_events = Some(cx.subscribe(&terminal, Self::on_terminal_event));
        self.terminal = Some(terminal);
        cx.notify();
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ended = None;
        self.start(self.emulator.size(), cx);
        self.set_title(None, cx);
        window.focus(&self.focus_handle, cx);
        self.restart_blink(cx);
    }

    fn on_terminal_event(
        &mut self,
        _: Entity<Terminal>,
        event: &TerminalEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::Output {
                bytes,
                reset,
                replay,
            } => {
                if *reset {
                    self.emulator = Emulator::new(self.emulator.size(), cursor_look(cx));
                }
                self.emulator.feed(bytes, *replay);
                self.respond(cx);
                self.flush = (self.emulator.held_until()).map(|until| Self::flush_at(until, cx));
            }
            TerminalEvent::Folder { path } => {
                if self.folder.as_ref() != Some(path) {
                    self.folder = Some(path.clone());
                    cx.emit(TerminalViewEvent::FolderChanged);
                }
                return;
            }
            TerminalEvent::Exited { code } => {
                self.end(Ended::Exited(*code));
                if *code == Some(0) {
                    cx.emit(TerminalViewEvent::Exited);
                }
            }
            TerminalEvent::Failed { error } => self.end(Ended::Failed(error.clone())),
        }
        cx.notify();
    }

    fn flush_at(until: Instant, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let wait = until.saturating_duration_since(Instant::now());
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.emulator.flush();
                this.respond(cx);
                cx.notify();
            })
            .ok();
        })
    }

    fn end(&mut self, ended: Ended) {
        self.ended = Some(ended);
        self.terminal = None;
        self.terminal_events = None;
        self.composing = None;
        self.reporting = None;
        self.blink = None;
    }

    fn respond(&mut self, cx: &mut Context<Self>) {
        let palette = Palette::new(cx.theme());
        let cell = self.metrics.map_or((8, 18), |metrics| {
            let pixels = |length: Pixels| f32::from(length).round() as u16;
            (pixels(metrics.width), pixels(metrics.height))
        });
        let signals = (self.emulator).signals(cell, |index, set| palette.rgb(index, set));
        for signal in signals {
            match signal {
                Signal::Reply(text) => self.send(text.into_bytes(), cx),
                Signal::Title(title) => self.set_title(title, cx),
                Signal::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            }
        }
    }

    fn set_title(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        let title = title.filter(|title| is_title(title)).map(Into::into);
        if self.title != title {
            self.title = title;
            cx.emit(TerminalViewEvent::TitleChanged);
        }
    }

    fn send(&self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.update(cx, |terminal, _| terminal.input(bytes));
        }
    }

    // For what the user types or pastes, which they want to see.
    fn type_in(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.emulator.scroll_to(0);
        self.emulator.clear_selection();
        self.restart_blink(cx);
        self.send(bytes, cx);
        cx.notify();
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !text.is_empty() {
            let bytes = keys::paste(text, self.emulator.mode());
            self.type_in(bytes, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.emulator.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_clipboard(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn clear(&mut self, _: &Clear, _: &mut Window, cx: &mut Context<Self>) {
        if self.emulator.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        self.emulator.clear_scrollback();
        // Only the shell knows where its prompt is, so clearing the screen is left to it.
        self.type_in(vec![0x0c], cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if self.ended.is_some() {
            if keystroke.key == "enter" && !modifiers.modified() {
                self.restart(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // The IME's, or typed with AltGr.
        if self.composing.is_some() || event.prefer_character_input {
            return;
        }
        let control = modifiers.control && modifiers.number_of_modifiers() == 1;
        // Interrupts only when there's nothing to copy, as Windows' own terminals do.
        if control
            && keystroke.key == "c"
            && !cfg!(target_os = "macos")
            && let Some(text) = self.emulator.selected_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.emulator.clear_selection();
            cx.notify();
            cx.stop_propagation();
        } else if control && keystroke.key == "v" && cfg!(windows) {
            self.paste_clipboard(&Paste, window, cx);
            cx.stop_propagation();
        } else if let Some(bytes) = keys::encode(keystroke, self.emulator.mode()) {
            self.type_in(bytes, cx);
            cx.stop_propagation();
        }
    }

    fn focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.is_active(window);
        match focused {
            true => self.restart_blink(cx),
            false => self.blink = None,
        }
        if self.emulator.mode().contains(TermMode::FOCUS_IN_OUT) {
            let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
            self.send(report.to_vec(), cx);
        }
        cx.notify();
    }

    fn is_active(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window) && window.is_window_active()
    }

    // The cursor stays on for a moment after a key, and blinks only if the user or the program wants it to.
    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_off = false;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let blinked = this.update(cx, |this, cx| {
                    let blinking = this.emulator.term().cursor_style().blinking;
                    let off = !this.blink_off && blinking && !cx.reduce_motion();
                    if off != this.blink_off {
                        this.blink_off = off;
                        cx.notify();
                    }
                });
                if blinked.is_err() {
                    return;
                }
            }
        }));
    }

    // The column and row on screen at a position, or the closest, and which half of the cell.
    fn locate(&self, position: Point<Pixels>) -> Option<((usize, usize), Side)> {
        let metrics = self.metrics?;
        let size = self.emulator.size();
        let at = position - self.origin;
        let column = (at.x / metrics.width).max(0.);
        let row = (at.y / metrics.height).max(0.) as usize;
        let last = usize::from(size.cols) - 1;
        let side = match column.fract() > 0.5 || column as usize > last {
            true => Side::Right,
            false => Side::Left,
        };
        let row = row.min(usize::from(size.rows) - 1);
        Some((((column as usize).min(last), row), side))
    }

    fn cell(&self, (column, row): (usize, usize)) -> Cell {
        let line = row as i32 - self.emulator.offset() as i32;
        Cell::new(Line(line), Column(column))
    }

    // Whether the program in the terminal takes the mouse. Shift keeps it from it.
    fn report(
        &mut self,
        action: Action,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        if modifiers.shift && self.reporting.is_none() {
            return false;
        }
        let Some((at, _)) = self.locate(position) else {
            return false;
        };
        let Some(report) = mouse::report(action, at, modifiers, self.emulator.mode()) else {
            return false;
        };
        if !matches!(action, Action::Move(_)) || self.reported != Some(at) {
            self.reported = Some(at);
            self.send(report, cx);
        }
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let (position, modifiers) = (event.position, event.modifiers);
        self.update_link(position, modifiers.secondary(cx), cx);
        if self.link.is_some() && event.button == MouseButton::Left {
            self.pressed_link = self.link.clone();
            return;
        }
        if self.report(Action::Press(event.button), position, modifiers, cx) {
            self.reporting = Some(event.button);
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let Some((at, side)) = self.locate(position) else {
            return;
        };
        let cell = self.cell(at);
        if modifiers.shift && self.emulator.term().selection.is_some() {
            self.emulator.extend_selection(cell, side);
        } else {
            let kind = match event.click_count {
                1 if modifiers.alt => SelectionType::Block,
                1 => SelectionType::Simple,
                2 => SelectionType::Semantic,
                _ => SelectionType::Lines,
            };
            self.emulator.select(kind, cell, side);
        }
        self.selecting = true;
        cx.notify();
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        self.pointer = event.position;
        if self.selecting {
            if event.pressed_button != Some(MouseButton::Left) {
                self.stop_selecting();
                return;
            }
            self.extend_to_pointer(cx);
            self.scroll_while_dragging(cx);
            return;
        }
        if over || self.reporting.is_some() {
            let held = (self.reporting).filter(|_| event.pressed_button.is_some());
            self.report(Action::Move(held), event.position, event.modifiers, cx);
        }
        let wanted = over && event.modifiers.secondary(cx);
        self.update_link(event.position, wanted, cx);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.reporting == Some(event.button) {
            let release = Action::Release(event.button);
            self.report(release, event.position, event.modifiers, cx);
            self.reporting = None;
        }
        if event.button != MouseButton::Left {
            return;
        }
        self.stop_selecting();
        if let Some(pressed) = self.pressed_link.take()
            && self.link.as_ref() == Some(&pressed)
        {
            cx.open_url(&pressed.uri);
        }
    }

    fn update_link(&mut self, position: Point<Pixels>, wanted: bool, cx: &mut Context<Self>) {
        let link = (self.locate(position).filter(|_| wanted))
            .and_then(|(at, _)| links::at(self.emulator.term(), self.cell(at)));
        if self.link != link {
            self.link = link;
            cx.notify();
        }
    }

    fn extend_to_pointer(&mut self, cx: &mut Context<Self>) {
        if let Some((at, side)) = self.locate(self.pointer) {
            self.emulator.extend_selection(self.cell(at), side);
            cx.notify();
        }
    }

    fn stop_selecting(&mut self) {
        self.selecting = false;
        self.drag_scroll = None;
    }

    // Lines to scroll by while the pointer is held above or below the grid, more the further.
    fn drag_distance(&self) -> i32 {
        let Some(metrics) = self.metrics else {
            return 0;
        };
        let height = metrics.height * f32::from(self.emulator.size().rows);
        let at = self.pointer.y - self.origin.y;
        let lines = |distance: Pixels| 1 + (distance / (metrics.height * 2.)) as i32;
        if at < px(0.) {
            lines(-at)
        } else if at > height {
            -lines(at - height)
        } else {
            0
        }
    }

    fn scroll_while_dragging(&mut self, cx: &mut Context<Self>) {
        if self.drag_distance() == 0 {
            self.drag_scroll = None;
            return;
        }
        if self.drag_scroll.is_some() {
            return;
        }
        self.drag_scroll = Some(cx.spawn(async move |this, cx| {
            loop {
                let scrolled = this.update(cx, |this, cx| {
                    this.emulator.scroll(this.drag_distance());
                    this.extend_to_pointer(cx);
                });
                if scrolled.is_err() {
                    return;
                }
                cx.background_executor().timer(DRAG_SCROLL_INTERVAL).await;
            }
        }));
    }

    fn scrolled(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(metrics) = self.metrics else {
            return;
        };
        cx.stop_propagation();
        let moved = event.delta.pixel_delta(metrics.height).y;
        if (moved > px(0.)) != (self.wheel > px(0.)) {
            self.wheel = px(0.);
        }
        self.wheel += moved;
        let whole = (self.wheel / metrics.height).trunc();
        self.wheel -= metrics.height * whole;
        let lines = whole as i32;
        if lines == 0 {
            return;
        }
        let mode = self.emulator.mode();
        let up = lines > 0;
        let shift = event.modifiers.shift;
        if mode.intersects(TermMode::MOUSE_MODE) && !shift {
            let wheel = if up {
                Action::WheelUp
            } else {
                Action::WheelDown
            };
            for _ in 0..lines.abs() {
                self.report(wheel, event.position, event.modifiers, cx);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) {
            // Such programs have no scrollback, but most scroll with the arrow keys.
            if mode.contains(TermMode::ALTERNATE_SCROLL) && !shift {
                let key = match (up, mode.contains(TermMode::APP_CURSOR)) {
                    (true, true) => "\x1bOA",
                    (true, false) => "\x1b[A",
                    (false, true) => "\x1bOB",
                    (false, false) => "\x1b[B",
                };
                let keys = key.repeat(lines.unsigned_abs() as usize);
                self.send(keys.into_bytes(), cx);
            }
        } else {
            self.emulator.scroll(lines);
            if self.selecting {
                self.extend_to_pointer(cx);
            }
            cx.notify();
        }
    }

    fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let paths = paths.paths().iter().map(|path| {
            let path = path.to_string_lossy();
            match path.contains(char::is_whitespace) {
                true => format!("\"{path}\""),
                false => path.into_owned(),
            }
        });
        let paths = paths.collect::<Vec<_>>().join(" ");
        self.paste_text(&paths, cx);
        window.focus(&self.focus_handle, cx);
    }

    fn fit(&mut self, size: TerminalSize, cx: &mut Context<Self>) {
        if self.terminal.is_none() {
            match self.ended {
                None => self.start(size, cx),
                Some(_) => self.emulator.resize(size),
            }
            return;
        }
        if self.emulator.size() == size {
            self.resize = None;
            return;
        }
        if (self.resize.as_ref()).is_some_and(|(to, _)| *to == size) {
            return;
        }
        let resize = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_DELAY).await;
            this.update(cx, |this, cx| {
                this.emulator.resize(size);
                if let Some(terminal) = &this.terminal {
                    terminal.update(cx, |terminal, _| terminal.resize(size));
                }
                cx.notify();
            })
            .ok();
        });
        self.resize = Some((size, resize));
    }

    fn layout(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Frame, Metrics) {
        self.emulator.set_cursor(cursor_look(cx));
        let metrics = Metrics::new(cx.settings().terminal_font_size(), window);
        // In lines, as the font's size may have changed since the scrollbar was placed.
        let line = self.metrics.map_or(metrics.height, |last| last.height);
        let wanted = (self.scroll.from_end() / line).round() as usize;
        let scale = window.scale_factor();
        let snap = |at: Pixels| px((f32::from(at) * scale).round() / scale);
        self.metrics = Some(metrics);
        self.origin = point(snap(bounds.left() + PADDING), snap(bounds.top() + PADDING));
        let cells = |length: Pixels, cell: Pixels, least: u16| {
            (((length - PADDING * 2.) / cell) as u16).clamp(least, 1000)
        };
        let size = TerminalSize {
            cols: cells(bounds.size.width, metrics.width, 2),
            rows: cells(bounds.size.height, metrics.height, 1),
        };
        self.fit(size, cx);

        if wanted != self.shown_offset {
            self.emulator.scroll_to(wanted);
        }
        self.shown_offset = self.emulator.offset();
        let history = self.emulator.term().history_size();
        self.scroll.set(
            bounds,
            metrics.height * history as f32,
            metrics.height * self.shown_offset as f32,
        );

        let cursor = Cursor {
            shown: self.ended.is_none(),
            focused: self.is_active(window),
            blink_off: self.blink_off,
            composing: self.composing.clone().map(Into::into),
        };
        let palette = Palette::new(cx.theme());
        let link = self.link.as_ref();
        let frame = Frame::new(&self.emulator, &palette, &metrics, cursor, link, window);
        let cursor_bounds = frame.cursor_bounds + self.origin;
        if self.cursor_bounds != cursor_bounds {
            self.cursor_bounds = cursor_bounds;
            // An IME's window follows the cursor.
            window.invalidate_character_coordinates();
        }
        (frame, metrics)
    }

    fn cursor_style(&self) -> CursorStyle {
        if self.link.is_some() {
            CursorStyle::PointingHand
        } else if self.emulator.mode().intersects(TermMode::MOUSE_MODE) {
            CursorStyle::Arrow
        } else {
            CursorStyle::IBeam
        }
    }

    fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, painted) = (cx.entity(), cx.entity());
        canvas(
            move |bounds, window, cx| {
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                let (frame, metrics) = view.update(cx, |this, cx| this.layout(bounds, window, cx));
                (hitbox, frame, metrics)
            },
            move |bounds, (hitbox, frame, metrics), window, cx| {
                let this = painted.read(cx);
                let (origin, focus) = (this.origin, this.focus_handle.clone());
                window.set_cursor_style(this.cursor_style(), &hitbox);
                let input = ElementInputHandler::new(bounds, painted.clone());
                window.handle_input(&focus, input, cx);
                listen(&painted, hitbox, window);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    frame.paint(bounds, origin, &metrics, window, cx)
                });
            },
        )
        .size_full()
    }

    fn notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (text, button) = match &self.ended {
            Some(Ended::Exited(None)) => (
                "This terminal ended when its host restarted".to_string(),
                Some("New shell"),
            ),
            Some(Ended::Exited(Some(code))) => (
                format!("The shell ended with exit code {code}"),
                Some("New shell"),
            ),
            Some(Ended::Failed(error)) => (self.explain(error), Some("Try again")),
            None if self.client.is_local() => return None,
            None => match self.client.status().read(cx) {
                ConnectionStatus::Connected { .. } => return None,
                _ => (
                    format!("Not connected to {}", self.client.host().name),
                    None,
                ),
            },
        };
        let restart = button.map(|label| {
            Button::new("terminal-restart")
                .label(label)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx)))
        });
        let text = Text::new(text).size(TextSize::Small).color(Color::Muted);
        let colors = &cx.theme().colors;
        let notice = div()
            .flex_none()
            .px(PADDING)
            .py(px(6.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .bg(colors.surface)
            .border_t_1()
            .border_color(colors.border)
            .child(div().min_w_0().child(text))
            .children(restart);
        Some(notice)
    }

    fn explain(&self, error: &ClientError) -> String {
        match error {
            ClientError::Command(error) if error.code == ErrorCode::Unsupported => {
                let host = &self.client.host().name;
                format!("{host} needs a newer version of Kune for terminals")
            }
            error => format!("Couldn't open the terminal: {error}"),
        }
    }

    fn menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> Menu + 'static + use<> {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let item = |label: &'static str, action: &dyn gpui::Action| {
                let item = MenuItem::new(label);
                match keymap::keys_for(action, cx) {
                    Some(keys) => item.keybinding(keys_text(&keys)),
                    None => item,
                }
            };
            let run = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let this = this.clone();
                move |window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| act(this, window, cx)).ok();
                }
            };
            let selected = (this.upgrade())
                .is_some_and(|this| this.read(cx).emulator.selected_text().is_some());
            let copy = run(|this, window, cx| this.copy(&Copy, window, cx));
            let paste = run(|this, window, cx| this.paste_clipboard(&Paste, window, cx));
            let clear = run(|this, window, cx| this.clear(&Clear, window, cx));
            let select_all = run(|this, _, cx| {
                this.emulator.select_all();
                cx.notify();
            });
            Menu::new()
                .item(item("Copy", &Copy).disabled(!selected).on_click(copy))
                .item(item("Paste", &Paste).on_click(paste))
                .item(MenuItem::new("Select all").on_click(select_all))
                .separator()
                .item(item("Clear", &Clear).on_click(clear))
        }
    }
}

// On the window rather than the element: a drag goes on outside it.
fn listen(view: &Entity<TerminalView>, hitbox: Hitbox, window: &mut Window) {
    window.on_mouse_event({
        let view = view.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let over = hitbox.is_hovered(window);
                view.update(cx, |this, cx| this.mouse_moved(event, over, cx));
            }
        }
    });
    let view = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            view.update(cx, |this, cx| this.mouse_up(event, cx));
        }
    });
}

// Windows names a console after its program's path until something names it better.
fn is_title(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && !title.to_ascii_lowercase().ends_with(".exe")
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = ContextMenu::new("terminal-menu")
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scrolled))
            .child(self.grid(cx))
            .menu(self.menu(cx));
        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste_clipboard))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(|_, _: &Close, _, cx| {
                cx.emit(TerminalViewEvent::CloseRequested);
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.update_link(this.pointer, event.modifiers.secondary(cx), cx);
            }))
            .on_drop(cx.listener(Self::drop_files))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(grid)
            .child(Scrollbar::vertical(&self.scroll))
            .children(self.notice(cx))
    }
}

// Typed text goes straight to the shell, so there's never any here but what an IME composes.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let composing: Vec<u16> = self.composing.as_deref()?.encode_utf16().collect();
        let range = range.start.min(composing.len())..range.end.min(composing.len());
        adjusted_range.replace(range.clone());
        Some(String::from_utf16_lossy(composing.get(range)?))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing.as_deref().map_or(0, utf16_len);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.as_deref().map(|text| 0..utf16_len(text))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = None;
        if !text.is_empty() {
            self.type_in(text.as_bytes().to_vec(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = (!text.is_empty()).then(|| text.to_string());
        self.emulator.scroll_to(0);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.cursor_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.ended.is_none()
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}
