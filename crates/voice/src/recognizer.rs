use std::{
    fs, iter,
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

use futures::channel::mpsc::UnboundedSender;
use sherpa_onnx::{
    LinearResampler, OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig, OnlineStream,
    OnlineTransducerModelConfig,
};

use crate::{
    Heard, VoiceError,
    model::{DECODER, ENCODER, JOINER, TOKENS},
};

const RATE: i32 = 16_000;
// More are slower: they wait for each other.
const THREADS: usize = 4;
// The first word gets lost without some quiet before it.
const LEAD: f32 = 0.4;
// How much quiet lets the last word out.
const TAIL: f32 = 0.48;
// It takes 750 MB of memory, and 3 seconds to load.
const UNLOAD_AFTER: Duration = Duration::from_secs(10 * 60);
// A muted microphone gives zeros or close to it; a quiet room is louder.
const SILENCE: f32 = 1e-4;
const SILENT_AFTER: f32 = 2.5;

pub(crate) enum Job {
    Start {
        session: u64,
        heard: UnboundedSender<Heard>,
    },
    Audio {
        session: u64,
        rate: i32,
        samples: Vec<f32>,
        peak: f32,
    },
    Finish {
        session: u64,
    },
    Cancel {
        session: u64,
    },
    // Says when it's done.
    Unload(futures::channel::oneshot::Sender<()>),
}

// One thread for the model: loading and listening both take long.
pub(crate) fn spawn(dir: PathBuf) -> mpsc::Sender<Job> {
    let (jobs, queue) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("kune-speech".into())
        .spawn(move || run(&dir, queue));
    if let Err(error) = spawned {
        tracing::error!("couldn't start listening: {error}");
    }
    jobs
}

fn run(dir: &Path, queue: mpsc::Receiver<Job>) {
    let mut recognizer: Option<OnlineRecognizer> = None;
    let mut current: Option<Session> = None;
    loop {
        let job = match queue.recv_timeout(UNLOAD_AFTER) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => {
                if current.is_none() {
                    recognizer = None;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match job {
            Job::Start { session, heard } => {
                current = None;
                // Nobody listens anymore once it's cancelled, which can be while the model loads.
                if heard.is_closed() {
                    continue;
                }
                if recognizer.is_none() {
                    recognizer = load(dir);
                }
                match &recognizer {
                    Some(recognizer) if !heard.is_closed() => {
                        let stream = recognizer.create_stream();
                        current = Some(Session::new(session, stream, heard));
                    }
                    Some(_) => {}
                    None => {
                        let _ = heard.unbounded_send(Heard::Failed(VoiceError::Model));
                    }
                }
            }
            Job::Audio {
                session,
                rate,
                samples,
                peak,
            } => {
                if let (Some(recognizer), Some(current)) = (&recognizer, &mut current)
                    && current.id == session
                {
                    current.listen(recognizer, rate, &samples, peak);
                }
            }
            Job::Finish { session } => {
                if let (Some(recognizer), Some(current)) = (
                    &recognizer,
                    current.take_if(|current| current.id == session),
                ) {
                    current.finish(recognizer);
                }
            }
            Job::Cancel { session } => {
                current.take_if(|current| current.id == session);
            }
            Job::Unload(done) => {
                current = None;
                recognizer = None;
                let _ = done.send(());
            }
        }
    }
}

struct Session {
    id: u64,
    stream: OnlineStream,
    // For the rate it's from, which another microphone changes.
    resampler: Option<(i32, LinearResampler)>,
    heard: UnboundedSender<Heard>,
    text: String,
    quiet: f32,
}

impl Session {
    fn new(id: u64, stream: OnlineStream, heard: UnboundedSender<Heard>) -> Self {
        stream.accept_waveform(RATE, &silence(LEAD));
        Self {
            id,
            stream,
            resampler: None,
            heard,
            text: String::new(),
            quiet: 0.,
        }
    }

    fn listen(&mut self, recognizer: &OnlineRecognizer, rate: i32, samples: &[f32], peak: f32) {
        self.note_silence(samples.len() as f32 / rate as f32, peak);
        if self
            .resampler
            .as_ref()
            .is_none_or(|(from, _)| *from != rate)
        {
            self.flush();
            self.resampler = LinearResampler::create(rate, RATE).map(|made| (rate, made));
        }
        if let Some((_, resampler)) = &self.resampler {
            (self.stream).accept_waveform(RATE, &resampler.resample(samples, false));
        }
        if !recognizer.is_ready(&self.stream) {
            return;
        }
        let text = decode(recognizer, &self.stream);
        if text != self.text {
            self.text = text.clone();
            let _ = self.heard.unbounded_send(Heard::Text(text));
        }
    }

    fn note_silence(&mut self, seconds: f32, peak: f32) {
        let was = self.quiet >= SILENT_AFTER;
        self.quiet = match peak < SILENCE {
            true => self.quiet + seconds,
            false => 0.,
        };
        let is = self.quiet >= SILENT_AFTER;
        if was != is {
            let _ = self.heard.unbounded_send(Heard::Silent(is));
        }
    }

    fn flush(&mut self) {
        if let Some((_, resampler)) = self.resampler.take() {
            (self.stream).accept_waveform(RATE, &resampler.resample(&[], true));
        }
    }

    fn finish(mut self, recognizer: &OnlineRecognizer) {
        self.flush();
        self.stream.accept_waveform(RATE, &silence(TAIL));
        self.stream.input_finished();
        let text = decode(recognizer, &self.stream);
        let _ = self.heard.unbounded_send(Heard::Done(text));
    }
}

fn silence(seconds: f32) -> Vec<f32> {
    iter::repeat_n(0., (RATE as f32 * seconds) as usize).collect()
}

fn decode(recognizer: &OnlineRecognizer, stream: &OnlineStream) -> String {
    while recognizer.is_ready(stream) {
        recognizer.decode(stream);
    }
    let result = recognizer.get_result(stream);
    result.map_or_else(String::new, |result| result.text.trim().to_owned())
}

fn load(dir: &Path) -> Option<OnlineRecognizer> {
    let path = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
    // Given as bytes: by path, it's opened in Windows' own encoding.
    let tokens = fs::read(dir.join(TOKENS))
        .inspect_err(|error| tracing::error!("couldn't read the speech model: {error}"))
        .ok()?;
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let recognizer = OnlineRecognizer::create(&OnlineRecognizerConfig {
        model_config: OnlineModelConfig {
            transducer: OnlineTransducerModelConfig {
                encoder: path(ENCODER),
                decoder: path(DECODER),
                joiner: path(JOINER),
            },
            tokens_buf: Some(tokens),
            num_threads: threads.min(THREADS) as i32,
            provider: Some("cpu".into()),
            ..Default::default()
        },
        decoding_method: Some("greedy_search".into()),
        ..Default::default()
    });
    let Some(recognizer) = recognizer else {
        tracing::error!("the speech model didn't load");
        return None;
    };
    // The first run is slower than the rest.
    let warm = recognizer.create_stream();
    warm.accept_waveform(RATE, &silence(1.));
    decode(&recognizer, &warm);
    Some(recognizer)
}
