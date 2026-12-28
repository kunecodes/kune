use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use cpal::{
    Device, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use futures::channel::mpsc::UnboundedSender;
use settings::Microphone;

use crate::{
    Heard, VoiceError,
    permission::{Permission, permission},
    recognizer::Job,
};

const REOPEN: usize = 5;
const REOPEN_EVERY: Duration = Duration::from_millis(200);
const ANSWERED_EVERY: Duration = Duration::from_millis(250);

// What's plugged in. Blocking, and cpal leaves the thread it's called on in COM's single-threaded
// mode: use it on a thread of its own, never on the system's pool, whose threads others share.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Microphones {
    pub all: Vec<Microphone>,
    // The system's, by name.
    pub default: Option<String>,
}

impl Microphones {
    pub(crate) fn find() -> Self {
        let host = cpal::default_host();
        let all = host.input_devices().map(|devices| {
            devices
                .filter_map(|device| {
                    Some(Microphone {
                        id: device.id().ok()?.to_string(),
                        name: name(&device),
                    })
                })
                .collect()
        });
        Self {
            all: all.unwrap_or_else(|error| {
                tracing::warn!("couldn't list the microphones: {error}");
                Vec::new()
            }),
            default: host.default_input_device().map(|device| name(&device)),
        }
    }
}

fn name(device: &Device) -> String {
    shorten(&device.to_string()).to_owned()
}

// Windows calls most of them "Microphone (2- Logitech PRO X)", with a number for the port.
fn shorten(name: &str) -> &str {
    let Some(inner) = (name.strip_prefix("Microphone (")).and_then(|name| name.strip_suffix(')'))
    else {
        return name;
    };
    match inner.split_once("- ") {
        Some((port, inner)) if port.parse::<u32>().is_ok() => inner,
        _ => inner,
    }
}

pub const BARS: usize = 11;
const STEP: Duration = Duration::from_millis(90);

// How loud it was lately, for the bars that move while it listens.
#[derive(Clone, Default)]
pub struct Levels(Arc<Mutex<Recent>>);

#[derive(Default)]
struct Recent {
    // Each the loudest of a `STEP`, the latest last.
    steps: VecDeque<f32>,
    peak: f32,
    since: Option<Instant>,
}

impl Levels {
    pub(crate) fn push(&self, peak: f32, now: Instant) {
        let mut recent = self.0.lock().unwrap();
        let since = *recent.since.get_or_insert(now);
        recent.peak = recent.peak.max(peak);
        if now.duration_since(since) >= STEP {
            let level = loudness(recent.peak);
            recent.steps.push_back(level);
            if recent.steps.len() > BARS + 1 {
                recent.steps.pop_front();
            }
            recent.peak = 0.;
            recent.since = Some(now);
        }
    }

    // From 0 to 1, moving on to the left between two steps.
    pub fn bars(&self, now: Instant) -> [f32; BARS] {
        let recent = self.0.lock().unwrap();
        let t = recent.since.map_or(0., |since| {
            now.saturating_duration_since(since).as_secs_f32() / STEP.as_secs_f32()
        });
        let missing = (BARS + 1).saturating_sub(recent.steps.len());
        let step = |i: usize| match i.checked_sub(missing) {
            Some(i) => recent.steps[i],
            None => 0.,
        };
        std::array::from_fn(|i| step(i) + (step(i + 1) - step(i)) * t.min(1.))
    }
}

// Speech is spread over a wide range of peaks, so by decibels: a quiet room is 0.
fn loudness(peak: f32) -> f32 {
    let decibels = 20. * peak.max(1e-6).log10();
    ((decibels + 48.) / 42.).clamp(0., 1.)
}

pub(crate) enum Control {
    Finish,
    Cancel,
    Split,
    Cut,
    // From the stream opened as this one, which can say so more than once.
    Lost(usize),
}

// Opens it on a thread of its own, which streams can't leave on every system, and sends what it
// hears as jobs. It's open until it's told to finish or cancel.
pub(crate) fn open(
    session: u64,
    chosen: Option<Microphone>,
    jobs: mpsc::Sender<Job>,
    levels: Levels,
    heard: UnboundedSender<Heard>,
) -> mpsc::Sender<Control> {
    let (control, controls) = mpsc::channel();
    let lost = control.clone();
    let failed = heard.clone();
    let spawned = thread::Builder::new()
        .name("kune-microphone".into())
        .spawn(move || {
            let mut feed = Feed {
                session,
                jobs: jobs.clone(),
                levels,
                lost,
                opened: 0,
            };
            let mut asking = permission() == Permission::Unasked;
            let mut stream = start(chosen.as_ref(), &feed, &heard);
            let end = loop {
                let open = match stream {
                    Ok(open) => open,
                    Err(error) => {
                        tracing::warn!("couldn't open the microphone: {error}");
                        let _ = heard.unbounded_send(Heard::Failed(error));
                        break Job::Cancel { session };
                    }
                };
                let control = loop {
                    let control = match asking {
                        true => controls.recv_timeout(ANSWERED_EVERY),
                        false => controls.recv().map_err(RecvTimeoutError::from),
                    };
                    match control {
                        Err(RecvTimeoutError::Timeout) => {
                            if permission() != Permission::Unasked {
                                asking = false;
                                break Ok(Control::Lost(feed.opened));
                            }
                        }
                        Ok(Control::Lost(opened)) if opened != feed.opened => {}
                        Ok(Control::Split) => _ = jobs.send(Job::Split { session }),
                        Ok(Control::Cut) => _ = jobs.send(Job::Cut { session }),
                        control => break control,
                    }
                };
                drop(open);
                match control {
                    Ok(Control::Finish) => break Job::Finish { session },
                    Ok(Control::Lost(_)) => {
                        feed.opened += 1;
                        stream = reopen(chosen.as_ref(), &feed, &heard);
                    }
                    _ => break Job::Cancel { session },
                }
            };
            let _ = jobs.send(end);
        });
    if let Err(error) = spawned {
        let error = VoiceError::Microphone(error.to_string());
        let _ = failed.unbounded_send(Heard::Failed(error));
    }
    control
}

#[derive(Clone)]
struct Feed {
    session: u64,
    jobs: mpsc::Sender<Job>,
    levels: Levels,
    lost: mpsc::Sender<Control>,
    opened: usize,
}

// The system takes a moment to name another default when one is unplugged.
fn reopen(
    chosen: Option<&Microphone>,
    feed: &Feed,
    heard: &UnboundedSender<Heard>,
) -> Result<Stream, VoiceError> {
    let mut result = start(chosen, feed, heard);
    for _ in 1..REOPEN {
        if matches!(result, Ok(_) | Err(VoiceError::Denied)) {
            break;
        }
        thread::sleep(REOPEN_EVERY);
        result = start(chosen, feed, heard);
    }
    result
}

fn start(
    chosen: Option<&Microphone>,
    feed: &Feed,
    heard: &UnboundedSender<Heard>,
) -> Result<Stream, VoiceError> {
    // macOS opens it all the same, and gives silence.
    if permission() == Permission::Denied {
        return Err(VoiceError::Denied);
    }
    let host = cpal::default_host();
    if let Some(chosen) = chosen {
        let device = (chosen.id.parse().ok()).and_then(|id| host.device_by_id(&id));
        match device.map(|device| stream(&device, feed)) {
            Some(Ok(stream)) => return Ok(stream),
            Some(Err(error)) => tracing::warn!("couldn't use {}: {error}", chosen.name),
            None => {}
        }
    }
    let mut device = host
        .default_input_device()
        .ok_or(VoiceError::NoMicrophone)?;
    // Windows opens "the default one" on a thread of the pool, and fails with RPC_E_CHANGED_MODE
    // if anything left that in single-threaded mode. By ID it opens here.
    if cfg!(windows)
        && let Some(found) = device.id().ok().and_then(|id| host.device_by_id(&id))
    {
        device = found;
    }
    let stream = stream(&device, feed)?;
    if let Some(chosen) = chosen {
        let _ = heard.unbounded_send(Heard::Fallback {
            chosen: chosen.name.clone(),
            used: name(&device),
        });
    }
    Ok(stream)
}

fn stream(device: &Device, feed: &Feed) -> Result<Stream, VoiceError> {
    let config = device.default_input_config()?;
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(device, config.into(), feed),
        SampleFormat::I16 => build::<i16>(device, config.into(), feed),
        SampleFormat::I32 => build::<i32>(device, config.into(), feed),
        SampleFormat::U8 => build::<u8>(device, config.into(), feed),
        format => {
            return Err(VoiceError::Microphone(format!("{format} isn't supported")));
        }
    }?;
    stream.play()?;
    Ok(stream)
}

fn build<T: SizedSample>(
    device: &Device,
    config: cpal::StreamConfig,
    feed: &Feed,
) -> Result<Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let rate = config.sample_rate as i32;
    let (feed, lost, opened) = (feed.clone(), feed.lost.clone(), feed.opened);
    device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let samples: Vec<f32> = (data.chunks(channels))
                .map(|frame| {
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32
                })
                .collect();
            let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
            feed.levels.push(peak, Instant::now());
            let _ = feed.jobs.send(Job::Audio {
                session: feed.session,
                rate,
                samples,
                peak,
            });
        },
        move |error| match error.kind() {
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun => {}
            _ => {
                tracing::warn!("the microphone stopped: {error}");
                let _ = lost.send(Control::Lost(opened));
            }
        },
        None,
    )
}

impl From<cpal::Error> for VoiceError {
    fn from(error: cpal::Error) -> Self {
        match error.kind() {
            ErrorKind::PermissionDenied => VoiceError::Denied,
            ErrorKind::DeviceNotAvailable => VoiceError::NoMicrophone,
            _ => VoiceError::Microphone(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_move_from_one_step_to_the_next() {
        let levels = Levels::default();
        let start = Instant::now();
        assert_eq!(levels.bars(start), [0.; BARS]);
        levels.push(1., start);
        levels.push(0., start + STEP);
        assert_eq!(levels.bars(start + STEP)[BARS - 1], 0.);
        assert_eq!(levels.bars(start + STEP * 2)[BARS - 1], 1.);
        levels.push(0., start + STEP * 2);
        let bars = levels.bars(start + STEP * 2);
        assert_eq!((bars[BARS - 2], bars[BARS - 1]), (0., 1.));
    }

    #[test]
    fn windows_names_are_shortened() {
        assert_eq!(shorten("Microphone (2- Logitech PRO X)"), "Logitech PRO X");
        assert_eq!(shorten("Microphone (USB- C)"), "USB- C");
        assert_eq!(shorten("Line In (Realtek)"), "Line In (Realtek)");
        assert_eq!(shorten("MacBook Pro Microphone"), "MacBook Pro Microphone");
    }

    #[test]
    fn a_quiet_room_is_nothing_and_talking_is_not() {
        assert_eq!(loudness(0.), 0.);
        assert_eq!(loudness(0.003), 0.);
        assert!(loudness(0.05) > 0.4);
        assert_eq!(loudness(0.6), 1.);
    }
}
