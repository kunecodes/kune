use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use tiny_skia::Pixmap;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, SIZE, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                MONITOR_DEFAULTTONEAREST, MonitorFromPoint, SelectObject,
            },
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST,
                MSG, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
                PostThreadMessageW, QS_ALLINPUT, RegisterClassW, SPI_GETCLIENTAREAANIMATION,
                SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
                ShowWindow, SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WM_APP,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{BOOL, PCWSTR, w},
};

use super::paint::{LEASH, PRESS, Pose, Sprite};
use crate::{
    CursorStyle, Error,
    motion::{Path, Point, Spring},
};

const CLASS: PCWSTR = w!("KuneAgentCursor");
/// An action never waits longer than this for its cursor.
const ARRIVAL_LIMIT: Duration = Duration::from_millis(1200);
/// Short, so it's there to see by its first click.
const FADE_IN: Duration = Duration::from_millis(100);
const FADE_OUT: Duration = Duration::from_millis(250);
/// How long it stays after the agent's last move. It comes back where it was.
const REST: Duration = Duration::from_secs(12);
/// How long after a move the name tucks away.
const QUIET: Duration = Duration::from_millis(800);
const MARK_PERIOD: Duration = Duration::from_millis(2400);
/// Between frames while only the mark moves, like Kune's `MarkSpinner`.
const MARK_FRAME: Duration = Duration::from_millis(33);

static NEXT: AtomicU64 = AtomicU64::new(0);
static STAGE: OnceLock<Option<Stage>> = OnceLock::new();

/// An agent's own cursor: a picture above everything that no click can hit.
pub(super) struct Cursor {
    id: u64,
    stage: &'static Stage,
}

/// The one thread that draws every agent's cursor.
struct Stage {
    thread: u32,
    cues: mpsc::Sender<(u64, Cue)>,
}

enum Cue {
    Enter(CursorStyle),
    Travel(Point, bool, mpsc::Sender<()>),
    Press,
    Leave,
}

impl Cursor {
    pub fn new(style: CursorStyle) -> Result<Self, Error> {
        let stage = (STAGE.get_or_init(Stage::open).as_ref())
            .ok_or_else(|| Error::Os("the agent's cursor couldn't be shown".into()))?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        stage.cue(id, Cue::Enter(style));
        Ok(Self { id, stage })
    }

    /// Returns once it's there.
    pub fn travel(&self, to: Point, quick: bool) {
        let (arrived, arrival) = mpsc::channel();
        self.stage.cue(self.id, Cue::Travel(to, quick, arrived));
        let _ = arrival.recv_timeout(ARRIVAL_LIMIT);
    }

    pub fn press(&self) {
        self.stage.cue(self.id, Cue::Press);
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.stage.cue(self.id, Cue::Leave);
    }
}

impl Stage {
    fn open() -> Option<Self> {
        let (cues, queue) = mpsc::channel();
        let (ready, thread) = mpsc::channel();
        thread::Builder::new()
            .name("agent-cursors".into())
            .spawn(move || unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                // Makes the message queue, so cues can wake it from now on.
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                    lpszClassName: CLASS,
                    ..Default::default()
                });
                let _ = ready.send(GetCurrentThreadId());
                perform(&queue);
            })
            .ok()?;
        Some(Self {
            thread: thread.recv().ok()?,
            cues,
        })
    }

    fn cue(&self, id: u64, cue: Cue) {
        let _ = self.cues.send((id, cue));
        let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

fn perform(queue: &mpsc::Receiver<(u64, Cue)>) {
    let mut actors: HashMap<u64, Actor> = HashMap::new();
    loop {
        let now = Instant::now();
        while let Ok((id, cue)) = queue.try_recv() {
            match cue {
                Cue::Enter(style) => match Actor::new(style) {
                    Ok(actor) => {
                        actors.insert(id, actor);
                    }
                    Err(error) => tracing::warn!(%error, "couldn't make an agent's cursor"),
                },
                Cue::Leave => {
                    actors.remove(&id);
                }
                Cue::Travel(to, quick, arrived) => {
                    if let Some(actor) = actors.get_mut(&id) {
                        actor.travel(to, quick, arrived, now);
                    }
                }
                Cue::Press => {
                    if let Some(actor) = actors.get_mut(&id) {
                        actor.press(now);
                    }
                }
            }
        }

        let next = (actors.values_mut().filter_map(|actor| actor.draw(now))).min();
        match next {
            Some(Duration::ZERO) => {
                // Waits for the screen's next frame.
                if unsafe { DwmFlush() }.is_err() {
                    thread::sleep(Duration::from_millis(16));
                }
            }
            wait => {
                let wait = wait.map_or(u32::MAX, |wait| wait.as_millis() as u32 + 1);
                unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) };
            }
        }
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&message) };
        }
    }
}

struct Actor {
    window: Layer,
    style: CursorStyle,
    sprite: Option<(u32, Sprite)>,
    at: Option<Point>,
    travel: Option<(Path, Instant, mpsc::Sender<()>)>,
    pressed: Option<Instant>,
    shown: Option<Instant>,
    last_move: Instant,
    /// The card, in screen pixels: it trails the pointer.
    card: Option<[Spring; 2]>,
    /// How much of the name is out, from 0 to 1.
    name: Spring,
    began: Instant,
    last_frame: Instant,
    next_frame: Instant,
}

impl Actor {
    fn new(style: CursorStyle) -> Result<Self, Error> {
        let now = Instant::now();
        Ok(Self {
            window: Layer::new()?,
            style,
            sprite: None,
            at: None,
            travel: None,
            pressed: None,
            shown: None,
            last_move: now,
            card: None,
            name: Spring::new(1.0),
            began: now,
            last_frame: now,
            next_frame: now,
        })
    }

    fn travel(&mut self, to: Point, quick: bool, arrived: mpsc::Sender<()>, now: Instant) {
        // The first time it comes in from close by.
        let from = self.at.unwrap_or(Point {
            x: to.x + 140.0,
            y: to.y + 100.0,
        });
        self.last_move = now;
        self.next_frame = now;
        self.shown.get_or_insert(now);
        self.window.raise();
        if from.distance(to) < 1.0 || !animations() {
            self.at = Some(to);
            self.travel = None;
            let _ = arrived.send(());
        } else {
            self.at = Some(from);
            self.travel = Some((Path::new(from, to, quick), now, arrived));
        }
    }

    fn press(&mut self, now: Instant) {
        self.last_move = now;
        self.next_frame = now;
        if self.at.is_some() && animations() {
            self.pressed = Some(now);
        }
    }

    /// Draws the frame for `now` and says how long until the next: zero while something moves.
    fn draw(&mut self, now: Instant) -> Option<Duration> {
        let (shown, mut at) = (self.shown?, self.at?);
        if now < self.next_frame {
            return Some(self.next_frame - now);
        }
        if let Some((path, started, arrived)) = &self.travel {
            match path.at(now - *started) {
                Some(point) => at = point,
                None => {
                    at = path.end();
                    let _ = arrived.send(());
                    self.travel = None;
                    self.last_move = now;
                }
            }
            self.at = Some(at);
        }
        self.pressed = self.pressed.filter(|pressed| now - *pressed < PRESS);

        let resting = now - self.last_move;
        let part = |time: Duration, of: Duration| (time.as_secs_f32() / of.as_secs_f32()).min(1.0);
        let mut opacity = part(now - shown, FADE_IN);
        if self.travel.is_none() && resting >= REST {
            opacity = opacity.min(1.0 - part(resting - REST, FADE_OUT));
        }
        if opacity <= 0.0 && resting >= REST {
            self.window.hide();
            self.shown = None;
            return None;
        }

        let animated = animations();
        let trailing = self.paint(at, opacity, animated, now);
        let moving = trailing
            || self.travel.is_some()
            || self.pressed.is_some()
            || now - shown < FADE_IN
            || resting >= REST;
        let wait = if moving {
            Duration::ZERO
        } else if animated {
            MARK_FRAME.min(REST - resting)
        } else if resting < QUIET {
            QUIET - resting
        } else {
            REST - resting
        };
        self.last_frame = now;
        self.next_frame = now + wait;
        Some(wait)
    }

    /// Whether the card or the name is still on its way.
    fn paint(&mut self, at: Point, opacity: f32, animated: bool, now: Instant) -> bool {
        let point = POINT {
            x: at.x.round() as i32,
            y: at.y.round() as i32,
        };
        let dpi = dpi(point);
        let scale = dpi as f32 / 96.0;
        let out = if self.travel.is_some() || now - self.last_move < QUIET {
            1.0
        } else {
            0.0
        };
        let card = self.card.get_or_insert([at.x, at.y].map(Spring::new));
        if animated {
            // It slept if it's been longer than that.
            let elapsed = (now - self.last_frame).min(Duration::from_millis(50));
            card[0].follow(at.x, 520.0, 36.0, elapsed);
            card[1].follow(at.y, 520.0, 36.0, elapsed);
            self.name.follow(out, 260.0, 30.0, elapsed);
            let (x, y) = (card[0].at - at.x, card[1].at - at.y);
            let short = (LEASH * scale / x.hypot(y).max(f32::EPSILON)).min(1.0);
            card[0].at = at.x + x * short;
            card[1].at = at.y + y * short;
        } else {
            *card = [at.x, at.y].map(Spring::new);
            self.name = Spring::new(out);
        }
        let trailing = !(card[0].rests_at(at.x, 0.5)
            && card[1].rests_at(at.y, 0.5)
            && self.name.rests_at(out, 0.004));

        let pose = Pose {
            card: (card[0].at - at.x, card[1].at - at.y),
            name: self.name.at,
            mark: animated.then(|| {
                let round = (now - self.began).as_secs_f32() / MARK_PERIOD.as_secs_f32();
                round.fract()
            }),
            pressed: self.pressed.map(|pressed| now - pressed),
        };
        if self.sprite.as_ref().is_none_or(|(drawn, _)| *drawn != dpi) {
            self.sprite = Some((dpi, Sprite::new(&self.style, scale)));
        }
        if let Some((_, sprite)) = &self.sprite
            && let Some(picture) = sprite.frame(&pose)
        {
            let corner = POINT {
                x: point.x - sprite.tip(),
                y: point.y - sprite.tip(),
            };
            self.window.show(corner, picture, (opacity * 255.0) as u8);
        }
        trailing
    }
}

fn dpi(at: POINT) -> u32 {
    let (mut x, mut y) = (96, 96);
    let _ = unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)
    };
    x
}

fn animations() -> bool {
    let mut on = BOOL(1);
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            Default::default(),
        )
    };
    on.as_bool()
}

struct Layer(HWND);

impl Layer {
    fn new() -> Result<Self, Error> {
        // Transparent lets clicks through, and no-activate keeps it from ever taking the focus.
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let window = unsafe {
            CreateWindowExW(
                style,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }?;
        Ok(Self(window))
    }

    fn raise(&self) {
        let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        let _ = unsafe { SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, keep) };
    }

    fn hide(&self) {
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    fn show(&self, corner: POINT, mut picture: Pixmap, opacity: u8) {
        let (width, height) = (picture.width() as i32, picture.height() as i32);
        for pixel in picture.data_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            if let Ok(bitmap) =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                let data = picture.data();
                std::ptr::copy_nonoverlapping(data.as_ptr(), bits.cast(), data.len());
                let previous = SelectObject(dc, bitmap.into());
                let shown = UpdateLayeredWindow(
                    self.0,
                    None,
                    Some(&corner),
                    Some(&SIZE {
                        cx: width,
                        cy: height,
                    }),
                    Some(dc),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                if let Err(error) = shown {
                    tracing::debug!(%error, "couldn't draw an agent's cursor");
                }
                SelectObject(dc, previous);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(dc);
            let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
