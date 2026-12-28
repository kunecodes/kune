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
    Heard, Said, VoiceError,
    corrector::Corrector,
    model::{DECODER, ENCODER, JOINER, LIVE, TOKENS},
    pauses::{KEEP, Pause, Pauses, said},
};

pub(crate) const RATE: i32 = 16_000;
// More are slower: they wait for each other.
const THREADS: usize = 4;
// The first word gets lost without some quiet before it.
const LEAD: f32 = 0.4;
// How much quiet lets the last word out.
const TAIL: f32 = 0.48;
// Correcting takes a twentieth of the time it took to say, and everything since then is corrected
// again at each pause: a pause to think isn't the end of a sentence.
const SETTLED_AFTER: f32 = 12.;
// Both models take 1.6 GB of memory, and seconds to load.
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
    // From now on, `Heard::Said` at each pause.
    Split {
        session: u64,
    },
    // As if there was a pause now.
    Cut {
        session: u64,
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

// One thread for the models: loading and listening both take long.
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
    let mut corrector = Corrector::default();
    let mut current: Option<Session> = None;
    loop {
        let job = match queue.recv_timeout(UNLOAD_AFTER) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => {
                if current.is_none() {
                    recognizer = None;
                    corrector.unload();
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
                    recognizer = load(&dir.join(LIVE.folder));
                }
                // After it, so the first words show sooner.
                corrector.load(dir);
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
                    current.listen(recognizer, &mut corrector, rate, &samples, peak);
                }
            }
            Job::Split { session } => {
                if let Some(current) = current.as_mut().filter(|current| current.id == session) {
                    current.split();
                }
            }
            Job::Cut { session } => {
                if let (Some(recognizer), Some(current)) = (&recognizer, &mut current)
                    && current.id == session
                {
                    current.cut(recognizer, &mut corrector);
                }
            }
            Job::Finish { session } => {
                if let (Some(recognizer), Some(current)) = (
                    &recognizer,
                    current.take_if(|current| current.id == session),
                ) {
                    current.finish(recognizer, &mut corrector);
                }
            }
            Job::Cancel { session } => {
                current.take_if(|current| current.id == session);
            }
            Job::Unload(done) => {
                current = None;
                recognizer = None;
                corrector.unload();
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
    // Written along since the last pause.
    text: String,
    // Corrected, and from then on what it was said as, to correct it again with what follows.
    corrected: String,
    audio: Vec<f32>,
    // Before that, and final.
    settled: String,
    silent: f32,
    pauses: Pauses,
    // Whether a pause ends a message.
    split: bool,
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
            corrected: String::new(),
            audio: Vec::new(),
            settled: String::new(),
            silent: 0.,
            pauses: Pauses::new(),
            split: false,
        }
    }

    fn listen(
        &mut self,
        recognizer: &OnlineRecognizer,
        corrector: &mut Corrector,
        rate: i32,
        samples: &[f32],
        peak: f32,
    ) {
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
            let samples = resampler.resample(samples, false);
            let samples = self.pauses.pass(samples, &self.text);
            self.feed(&samples);
        }
        if recognizer.is_ready(&self.stream) {
            let text = decode(recognizer, &self.stream);
            if text != self.text {
                self.text = text;
                self.pauses.text_changed();
                self.tell();
            }
        }
        let pause = match self.split {
            true => self.pauses.reached(&self.whole()),
            false => self.pauses.reached(&self.text),
        };
        match pause {
            Some(Pause::Message) if self.split => {
                if !self.pauses.is_quiet() {
                    // The next message has begun.
                    let end = (self.audio.len()).saturating_sub((KEEP * RATE as f32) as usize);
                    self.audio.truncate(end);
                }
                self.say(recognizer, corrector);
            }
            Some(Pause::Message) => {
                self.correct(corrector);
                self.tell();
                let long = self.audio.len() as f32 > SETTLED_AFTER * RATE as f32;
                if long && self.pauses.is_quiet() {
                    self.settled = join(&self.settled, &std::mem::take(&mut self.corrected));
                    self.audio.clear();
                }
                self.restart(recognizer);
            }
            Some(Pause::Noise) => {
                self.restart(recognizer);
            }
            None => {}
        }
    }

    // What's dictated already goes at the next pause too.
    fn split(&mut self) {
        self.split = true;
        self.pauses = Pauses::new();
    }

    fn feed(&mut self, samples: &[f32]) {
        self.stream.accept_waveform(RATE, samples);
        self.audio.extend(samples);
    }

    fn whole(&self) -> String {
        join(&join(&self.settled, &self.corrected), &self.text)
    }

    fn tell(&self) {
        let _ = self.heard.unbounded_send(Heard::Text(self.whole()));
    }

    // What's written along becomes part of `corrected`.
    fn correct(&mut self, corrector: &mut Corrector) {
        if self.text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text);
        self.corrected =
            (corrector.correct(&self.audio)).unwrap_or_else(|| join(&self.corrected, &text));
    }

    // The end of a message.
    fn say(&mut self, recognizer: &OnlineRecognizer, corrector: &mut Corrector) {
        let mut what = said(&self.whole());
        // The rest can wait to be right.
        if matches!(what, Said::Message(_)) {
            self.correct(corrector);
            what = said(&self.whole());
        }
        let _ = self.heard.unbounded_send(Heard::Said(what));
        self.settled.clear();
        self.corrected.clear();
        self.audio.clear();
        let begun = self.restart(recognizer);
        self.audio.extend(begun);
    }

    // For what's said next, of which it returns what was heard already.
    fn restart(&mut self, recognizer: &OnlineRecognizer) -> Vec<f32> {
        self.stream = recognizer.create_stream();
        self.stream.accept_waveform(RATE, &silence(LEAD));
        self.text.clear();
        let begun = self.pauses.restart();
        self.stream.accept_waveform(RATE, &begun);
        begun
    }

    fn cut(&mut self, recognizer: &OnlineRecognizer, corrector: &mut Corrector) {
        self.last_words(recognizer);
        self.say(recognizer, corrector);
    }

    fn note_silence(&mut self, seconds: f32, peak: f32) {
        let was = self.silent >= SILENT_AFTER;
        self.silent = match peak < SILENCE {
            true => self.silent + seconds,
            false => 0.,
        };
        let is = self.silent >= SILENT_AFTER;
        if was != is {
            let _ = self.heard.unbounded_send(Heard::Silent(is));
        }
    }

    fn flush(&mut self) {
        if let Some((_, resampler)) = self.resampler.take() {
            self.feed(&resampler.resample(&[], true));
        }
    }

    fn last_words(&mut self, recognizer: &OnlineRecognizer) {
        self.flush();
        self.stream.accept_waveform(RATE, &silence(TAIL));
        self.stream.input_finished();
        self.text = decode(recognizer, &self.stream);
    }

    fn finish(mut self, recognizer: &OnlineRecognizer, corrector: &mut Corrector) {
        self.last_words(recognizer);
        self.correct(corrector);
        let _ = self.heard.unbounded_send(Heard::Done(self.whole()));
    }
}

fn join(before: &str, after: &str) -> String {
    match before.is_empty() || after.is_empty() {
        true => format!("{before}{after}"),
        false => format!("{before} {after}"),
    }
}

pub(crate) fn threads() -> i32 {
    let threads = thread::available_parallelism().map_or(1, usize::from);
    threads.min(THREADS) as i32
}

pub(crate) fn silence(seconds: f32) -> Vec<f32> {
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
    let recognizer = OnlineRecognizer::create(&OnlineRecognizerConfig {
        model_config: OnlineModelConfig {
            transducer: OnlineTransducerModelConfig {
                encoder: path(ENCODER),
                decoder: path(DECODER),
                joiner: path(JOINER),
            },
            tokens_buf: Some(tokens),
            num_threads: threads(),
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
