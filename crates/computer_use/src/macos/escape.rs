use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, Thread},
    time::Instant,
};

use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

use crate::taps::Taps;

const ESCAPE: i64 = 53;

/// Hears the person press escape twice, whichever app they're in. The app gets the keys too: it
/// only listens, so no key has to wait for it.
pub(super) struct Escapes {
    heard: Arc<Heard>,
    tap: Option<Tap>,
    listening: bool,
}

struct Heard {
    taps: Mutex<Taps>,
    twice: AtomicBool,
    drawing: Thread,
}

struct Tap(CFRetained<CFMachPort>);

// Turning a tap on and off is allowed from any thread.
unsafe impl Send for Tap {}

impl Escapes {
    /// Wakes `drawing` when it happens.
    pub fn new(drawing: Thread) -> Self {
        Self {
            heard: Arc::new(Heard {
                taps: Mutex::default(),
                twice: AtomicBool::new(false),
                drawing,
            }),
            tap: None,
            listening: false,
        }
    }

    pub fn listen(&mut self, on: bool) {
        if on == self.listening {
            return;
        }
        self.listening = on;
        *lock(&self.heard) = Taps::default();
        if on && self.tap.is_none() {
            self.tap = tap(self.heard.clone());
        }
        match &self.tap {
            Some(tap) => CGEvent::tap_enable(&tap.0, on),
            None => tracing::warn!("can't listen for escape"),
        }
    }

    pub fn twice(&self) -> bool {
        self.heard.twice.swap(false, Ordering::SeqCst) && self.listening
    }
}

fn lock(heard: &Heard) -> std::sync::MutexGuard<'_, Taps> {
    heard.taps.lock().unwrap_or_else(PoisonError::into_inner)
}

/// With a thread that gets its events for as long as the app runs.
fn tap(heard: Arc<Heard>) -> Option<Tap> {
    let (ready, tap) = mpsc::channel();
    let keys = [CGEventType::KeyDown, CGEventType::KeyUp];
    thread::Builder::new()
        .name("agent-escape".into())
        .spawn(move || {
            let tap = unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::SessionEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::ListenOnly,
                    keys.iter().fold(0, |mask, key| mask | 1 << key.0),
                    Some(hear),
                    Arc::as_ptr(&heard).cast_mut().cast(),
                )
            };
            let source = CFMachPort::new_run_loop_source(None, tap.as_deref(), 0);
            let (Some(tap), Some(source), Some(events)) = (tap, source, CFRunLoop::current())
            else {
                return;
            };
            events.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
            let _ = ready.send(Tap(tap));
            // `heard` lives as long as this, and it doesn't end.
            CFRunLoop::run();
        })
        .ok()?;
    tap.recv().ok()
}

unsafe extern "C-unwind" fn hear(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    heard: *mut c_void,
) -> *mut CGEvent {
    let (heard, key) = unsafe { (&*heard.cast::<Heard>(), event.as_ref()) };
    let field = |field| CGEvent::integer_value_field(Some(key), field);
    // Not those an agent typed.
    let ours = field(CGEventField::EventSourceUnixProcessID) == i64::from(std::process::id());
    let is_key = kind == CGEventType::KeyDown || kind == CGEventType::KeyUp;
    if is_key && !ours {
        let escape = field(CGEventField::KeyboardEventKeycode) == ESCAPE;
        let down = kind == CGEventType::KeyDown;
        if lock(heard).key(escape, down, Instant::now()) {
            heard.twice.store(true, Ordering::SeqCst);
            heard.drawing.unpark();
        }
    }
    event.as_ptr()
}
