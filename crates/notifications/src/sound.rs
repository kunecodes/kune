use std::{
    collections::VecDeque,
    io::Cursor,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use assets::Assets;
use gpui::{App, AssetSource, Global};
use rodio::{Decoder, DeviceSinkBuilder, Source};
use settings::Settings;

// The device still has the end of a sound buffered once the mixer is through with it.
const DEVICE_TAIL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sound {
    Done,
    Approval,
    Question,
    Failed,
    Pairing,
}

impl Sound {
    fn path(self) -> &'static str {
        match self {
            Sound::Done => "sounds/done.wav",
            Sound::Approval => "sounds/approval.wav",
            Sound::Question => "sounds/question.wav",
            Sound::Failed => "sounds/failed.wav",
            Sound::Pairing => "sounds/pairing.wav",
        }
    }

    fn decode(self) -> Option<Decoder<Cursor<Vec<u8>>>> {
        let file = Assets.load(self.path()).ok()??;
        Decoder::new_wav(Cursor::new(file.into_owned())).ok()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Request {
    sound: Sound,
    gain: f32,
    preview: bool,
}

// Plays sounds one after another on its own thread, which ends when this is dropped. The audio
// device is only open while something plays.
struct Player(Option<Sender<Request>>);

impl Global for Player {}

impl Player {
    fn new() -> Self {
        let (requests, queue) = channel();
        let spawned = thread::Builder::new()
            .name("notification-sounds".into())
            .spawn(move || run(queue));
        if let Err(error) = &spawned {
            tracing::error!(%error, "couldn't start the notification sounds thread");
        }
        Self(spawned.is_ok().then_some(requests))
    }
}

pub(crate) fn play(sound: Sound, cx: &mut App) {
    request(sound, false, cx);
}

// Lets the user hear the volume they picked, cutting off what plays.
pub fn preview(cx: &mut App) {
    request(Sound::Done, true, cx);
}

fn request(sound: Sound, preview: bool, cx: &mut App) {
    let gain = gain(cx.settings().notification_volume());
    if !cx.has_global::<Player>() {
        cx.set_global(Player::new());
    }
    if let Some(requests) = &cx.global::<Player>().0 {
        let request = Request {
            sound,
            gain,
            preview,
        };
        requests.send(request).ok();
    }
}

// Squared, since loudness isn't linear: 50% is a quarter of the amplitude, 12 dB down.
fn gain(percent: f32) -> f32 {
    (percent / 100.).powi(2)
}

fn run(requests: Receiver<Request>) {
    while let Ok(first) = requests.recv() {
        let mut sink = match DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => sink,
            Err(error) => {
                tracing::warn!(%error, "couldn't play a notification sound");
                continue;
            }
        };
        sink.log_on_drop(false);
        let mut queue = VecDeque::from([first]);
        while let Some(playing) = queue.pop_front() {
            let Some(source) = playing.sound.decode() else {
                tracing::error!(?playing, "notification sound is missing or broken");
                continue;
            };
            // By the clock, since a device that's unplugged meanwhile never finishes.
            let length = source.total_duration().unwrap_or(Duration::from_secs(2));
            let end = Instant::now() + length;
            // Stops when dropped.
            let player = rodio::Player::connect_new(sink.mixer());
            player.append(source.amplify(playing.gain));
            while let Ok(new) = requests.recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                if enqueue(&mut queue, playing, new) {
                    break;
                }
            }
        }
        thread::sleep(DEVICE_TAIL);
    }
}

// Several agents finishing at once make the sound once. True when `new` can't wait.
fn enqueue(queue: &mut VecDeque<Request>, playing: Request, new: Request) -> bool {
    if new.preview {
        queue.push_front(new);
    } else if new.sound != playing.sound && !queue.iter().any(|other| other.sound == new.sound) {
        queue.push_back(new);
    }
    new.preview
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_embedded_and_decode() {
        for sound in [
            Sound::Done,
            Sound::Approval,
            Sound::Question,
            Sound::Failed,
            Sound::Pairing,
        ] {
            let source = sound.decode().unwrap();
            let length = source.total_duration().unwrap();
            assert!(length > Duration::from_secs(1) && length < Duration::from_secs(2));
            assert_eq!(source.channels().get(), 2);
            assert!(source.map(f32::abs).fold(0., f32::max) > 0.1);
        }
    }

    #[test]
    fn repeats_wait_collapsed_but_a_preview_cuts_in() {
        let request = |sound, preview| Request {
            sound,
            gain: 1.,
            preview,
        };
        let playing = request(Sound::Done, false);
        let failed = request(Sound::Failed, false);
        let mut queue = VecDeque::new();
        for new in [playing, failed, playing, failed] {
            assert!(!enqueue(&mut queue, playing, new));
        }
        assert_eq!(queue, [failed]);

        let preview = request(Sound::Done, true);
        assert!(enqueue(&mut queue, preview, preview));
        assert_eq!(queue, [preview, failed]);
    }

    #[test]
    fn half_the_volume_is_a_quarter_of_the_amplitude() {
        assert_eq!(gain(100.), 1.);
        assert_eq!(gain(50.), 0.25);
    }
}
