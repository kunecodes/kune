use std::{path::Path, thread};

use sherpa_onnx::{
    OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
};

use crate::{
    model::{CORRECTING, DECODER, ENCODER, JOINER, TOKENS},
    recognizer::{RATE, silence, threads},
};

type Loading = thread::JoinHandle<Option<OfflineRecognizer>>;

// The model that hears a whole sentence at once, which gets more words right than writing along.
#[derive(Default)]
pub(crate) struct Corrector {
    loading: Option<Loading>,
    loaded: Option<OfflineRecognizer>,
}

impl Corrector {
    pub fn load(&mut self, dir: &Path) {
        if self.loading.is_some() || self.loaded.is_some() {
            return;
        }
        let dir = dir.join(CORRECTING.folder);
        self.loading = thread::Builder::new()
            .name("kune-speech-corrector".into())
            .spawn(move || load(&dir))
            .inspect_err(|error| tracing::error!("couldn't load the correcting model: {error}"))
            .ok();
    }

    // Once it returns, its files are free: Windows keeps those that are in use.
    pub fn unload(&mut self) {
        if let Some(loading) = self.loading.take() {
            let _ = loading.join();
        }
        self.loaded = None;
    }

    // `None` if it made nothing of it, or didn't load: what was written along stays then.
    pub fn correct(&mut self, samples: &[f32]) -> Option<String> {
        if let Some(loading) = self.loading.take() {
            self.loaded = loading.join().ok().flatten();
        }
        let text = transcribe(self.loaded.as_ref()?, samples)?;
        is_latin(&text).then_some(text)
    }
}

fn transcribe(recognizer: &OfflineRecognizer, samples: &[f32]) -> Option<String> {
    let stream = recognizer.create_stream();
    stream.accept_waveform(RATE, samples);
    recognizer.decode(&stream);
    let text = stream.get_result()?.text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

// It knows Russian and Greek too, and nobody can tell it that this is English.
fn is_latin(text: &str) -> bool {
    text.chars().all(|c| !c.is_alphabetic() || c < '\u{250}')
}

fn load(dir: &Path) -> Option<OfflineRecognizer> {
    let path = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
    let recognizer = OfflineRecognizer::create(&OfflineRecognizerConfig {
        model_config: OfflineModelConfig {
            transducer: OfflineTransducerModelConfig {
                encoder: path(ENCODER),
                decoder: path(DECODER),
                joiner: path(JOINER),
            },
            tokens: path(TOKENS),
            num_threads: threads(),
            provider: Some("cpu".into()),
            model_type: Some("nemo_transducer".into()),
            ..Default::default()
        },
        decoding_method: Some("greedy_search".into()),
        ..Default::default()
    });
    let Some(recognizer) = recognizer else {
        tracing::error!("the correcting model didn't load");
        return None;
    };
    // The first run is slower than the rest.
    transcribe(&recognizer, &silence(1.));
    Some(recognizer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_alphabet_is_a_mistake() {
        assert!(is_latin("Open Jörg's café, it's 5 € cheaper – really."));
        assert!(!is_latin("Откройте файл."));
    }
}
