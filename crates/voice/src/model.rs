use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use sha2::{Digest, Sha256};
use ureq::http::StatusCode;

use crate::VoiceError;

const HUGGING_FACE: &str = "https://huggingface.co";

pub(crate) struct Model {
    // Another version gets another folder, so what's there of this one doesn't pass for it.
    pub folder: &'static str,
    source: &'static str,
    files: &'static [ModelFile],
}

struct ModelFile {
    name: &'static str,
    size: u64,
    sha256: &'static str,
}

pub(crate) const ENCODER: &str = "encoder.int8.onnx";
pub(crate) const DECODER: &str = "decoder.int8.onnx";
pub(crate) const JOINER: &str = "joiner.int8.onnx";
pub(crate) const TOKENS: &str = "tokens.txt";

// NVIDIA's Nemotron Speech Streaming 0.6B, English, in steps of 160 ms: writes along.
pub(crate) const LIVE: Model = Model {
    folder: "nemotron-en-0.6b-160ms",
    source: "csukuangfj2/sherpa-onnx-nemotron-speech-streaming-en-0.6b-160ms-int8-2026-04-25/resolve/237e551abd7a411ef92d3595454d9f6ab5fe7d6c",
    files: &[
        ModelFile {
            name: TOKENS,
            size: 8_952,
            sha256: "dc0b4584ab2e4ddbf888425c076c61b736e7356a015250db7d307e6f1a8188ff",
        },
        ModelFile {
            name: JOINER,
            size: 1_735_862,
            sha256: "a35eac38a22ebceb04d230ed7afe0d68f446ba6914a036b97f14fece95967e23",
        },
        ModelFile {
            name: DECODER,
            size: 7_257_753,
            sha256: "0be9702c2f427a2b6bb241d298e0d3836a558de1f5b9fd3018f1cce6e2b3fa98",
        },
        ModelFile {
            name: ENCODER,
            size: 652_916_849,
            sha256: "71111f61b18e1e65e01e369434a5c0434868d2f44892742ae54240600c681209",
        },
    ],
};

// Moondream's Parakeet Ultra, from NVIDIA's Parakeet TDT 0.6B v3: hears all of it, then corrects.
pub(crate) const CORRECTING: Model = Model {
    folder: "parakeet-ultra-0.6b",
    source: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8/resolve/4b0343cafa24552cee726dedd0c36d7aaf97d87d",
    files: &[
        ModelFile {
            name: TOKENS,
            size: 93_939,
            sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        },
        ModelFile {
            name: JOINER,
            size: 6_355_277,
            sha256: "8a71aaccfdba3d451775507a889afd2257d2e754463fd81095a8c8f290f924c2",
        },
        ModelFile {
            name: DECODER,
            size: 11_845_274,
            sha256: "1fab98fe6c12aded87d2da66272cc9e148d0a0044ce3850a12fe56302ec4a922",
        },
        ModelFile {
            name: ENCODER,
            size: 653_312_951,
            sha256: "11c856ea0e80397aeff33bdb14ff80e7adf67d331da1797626a9c57b16aa1250",
        },
    ],
};

const MODELS: &[Model] = &[LIVE, CORRECTING];

// Of all of them.
pub const SIZE: u64 = {
    let (mut size, mut model) = (0, 0);
    while model < MODELS.len() {
        let mut file = 0;
        while file < MODELS[model].files.len() {
            size += MODELS[model].files[file].size;
            file += 1;
        }
        model += 1;
    }
    size
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
// Of a whole file; `Voice` notices a download that stands still long before.
const BODY_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
const CHUNK: usize = 64 * 1024;

// Shared with the thread that downloads.
#[derive(Default)]
pub(crate) struct Progress {
    pub received: AtomicU64,
    pub cancelled: AtomicBool,
    // By the user: what's there of it goes too.
    pub unwanted: AtomicBool,
}

impl Progress {
    fn check(&self) -> Result<(), VoiceError> {
        match self.cancelled.load(Ordering::Relaxed) {
            true => Err(VoiceError::Cancelled),
            false => Ok(()),
        }
    }
}

// Where the models are, and where they come from. Blocking: use it off the main thread.
#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
    url: String,
    models: &'static [Model],
}

impl Store {
    pub fn new() -> Self {
        Self::at(
            paths::speech_models_dir().to_owned(),
            HUGGING_FACE.into(),
            MODELS,
        )
    }

    fn at(dir: PathBuf, url: String, models: &'static [Model]) -> Self {
        Self { dir, url, models }
    }

    // With a folder for each model.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    // A file only gets its name once it's whole and checked.
    pub fn is_installed(&self) -> bool {
        (self.models.iter()).all(|model| (model.files.iter()).all(|file| self.has(model, file)))
    }

    fn has(&self, model: &Model, file: &ModelFile) -> bool {
        size(&self.dir.join(model.folder).join(file.name)) == Some(file.size)
    }

    pub fn remove(&self) -> Result<(), VoiceError> {
        for model in self.models {
            match fs::remove_dir_all(self.dir.join(model.folder)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(disk(error)),
                _ => {}
            }
        }
        Ok(())
    }

    // Goes on where one that failed ended.
    pub fn download(&self, progress: &Progress) -> Result<(), VoiceError> {
        let agent = agent(self.url.starts_with("https:"));
        let mut before = 0;
        for model in self.models {
            fs::create_dir_all(self.dir.join(model.folder)).map_err(disk)?;
            for file in model.files {
                if !self.has(model, file) {
                    self.fetch(&agent, model, file, before, progress)?;
                }
                before += file.size;
                progress.received.store(before, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    fn fetch(
        &self,
        agent: &ureq::Agent,
        model: &Model,
        file: &ModelFile,
        before: u64,
        progress: &Progress,
    ) -> Result<(), VoiceError> {
        let dir = self.dir.join(model.folder);
        let part = dir.join(format!("{}.part", file.name));
        let mut hash = Sha256::new();
        let mut received = match size(&part) {
            Some(size) if size <= file.size => read_into(&part, &mut hash, progress)?,
            _ => 0,
        };
        if received < file.size {
            let mut request = agent.get(format!("{}/{}/{}", self.url, model.source, file.name));
            if received > 0 {
                request = request.header("Range", format!("bytes={received}-"));
            }
            let mut response = request.call().map_err(network)?;
            let resumes = received > 0 && response.status() == StatusCode::PARTIAL_CONTENT;
            if !resumes {
                received = 0;
                hash = Sha256::new();
            }
            let mut out = OpenOptions::new()
                .create(true)
                .write(true)
                .append(resumes)
                .truncate(!resumes)
                .open(&part)
                .map_err(disk)?;
            let mut body = response.body_mut().as_reader();
            let mut chunk = vec![0; CHUNK];
            loop {
                let read = body.read(&mut chunk).map_err(network)?;
                progress.check()?;
                if read == 0 {
                    break;
                }
                received += read as u64;
                if received > file.size {
                    break;
                }
                hash.update(&chunk[..read]);
                out.write_all(&chunk[..read]).map_err(disk)?;
                progress
                    .received
                    .store(before + received, Ordering::Relaxed);
            }
            out.sync_all().map_err(disk)?;
        }
        if received < file.size {
            return Err(VoiceError::Network("the connection was cut".into()));
        }
        if received > file.size || hex::encode(hash.finalize()) != file.sha256 {
            fs::remove_file(&part).map_err(disk)?;
            return Err(VoiceError::Damaged);
        }
        fs::rename(&part, dir.join(file.name)).map_err(disk)
    }
}

fn read_into(path: &Path, hash: &mut Sha256, progress: &Progress) -> Result<u64, VoiceError> {
    let mut file = File::open(path).map_err(disk)?;
    let mut chunk = vec![0; CHUNK];
    let mut total = 0;
    loop {
        progress.check()?;
        match file.read(&mut chunk).map_err(disk)? {
            0 => return Ok(total),
            read => {
                hash.update(&chunk[..read]);
                total += read as u64;
            }
        }
    }
}

fn size(path: &Path) -> Option<u64> {
    Some(path.metadata().ok()?.len())
}

fn disk(error: io::Error) -> VoiceError {
    VoiceError::Disk(error.to_string())
}

fn network(error: impl ToString) -> VoiceError {
    VoiceError::Network(error.to_string())
}

// ring rather than aws-lc-rs, as in `account::Api`.
#[allow(deprecated)]
fn agent(https_only: bool) -> ureq::Agent {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    ureq::Agent::config_builder()
        .https_only(https_only)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        .timeout_recv_body(Some(BODY_TIMEOUT))
        .user_agent("kune")
        .tls_config(tls)
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::Mutex,
        thread,
    };

    use tempfile::TempDir;

    use super::*;

    const GOOD: &[Model] = &[
        Model {
            folder: "one",
            source: "x",
            files: &[ModelFile {
                name: "a",
                size: 5,
                sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
            }],
        },
        Model {
            folder: "two",
            source: "y",
            files: &[ModelFile {
                name: "b",
                size: 5,
                sha256: "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7",
            }],
        },
    ];

    // Serves "hello" at /x/a and `b` at /y/b, and notes what's asked for.
    fn serve(b: &'static [u8]) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let head: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let path = head[0].split(' ').nth(1).unwrap().to_owned();
                let from = (head.iter()).find_map(|line| {
                    let range = line.to_lowercase();
                    let from = range.strip_prefix("range: bytes=")?.strip_suffix('-')?;
                    from.parse::<usize>().ok()
                });
                let body = if path == "/x/a" { b"hello" } else { b };
                let (status, body) = match from {
                    Some(from) => ("206 Partial Content", &body[from..]),
                    None => ("200 OK", body),
                };
                log.lock()
                    .unwrap()
                    .push(format!("{path} {}", from.unwrap_or(0)));
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
        });
        (address, asked)
    }

    fn store(b: &'static [u8]) -> (TempDir, Store, Arc<Mutex<Vec<String>>>) {
        let dir = tempfile::tempdir().unwrap();
        let (url, asked) = serve(b);
        let store = Store::at(dir.path().join("model"), url, GOOD);
        (dir, store, asked)
    }

    #[test]
    fn it_is_installed_once_every_file_is_checked() {
        let (_dir, store, _) = store(b"world");
        assert!(!store.is_installed());
        let progress = Progress::default();
        store.download(&progress).unwrap();
        assert!(store.is_installed());
        assert_eq!(progress.received.load(Ordering::Relaxed), 10);
        store.remove().unwrap();
        assert!(!store.is_installed());
        store.remove().unwrap();
    }

    #[test]
    fn a_damaged_file_is_not_kept() {
        for bad in [&b"w0rld"[..], b"worlds"] {
            let (_dir, store, _) = store(bad);
            let result = store.download(&Progress::default());
            assert_eq!(result, Err(VoiceError::Damaged));
            assert!(!store.is_installed());
            assert!(!store.dir().join("two/b.part").exists());
        }
    }

    #[test]
    fn a_failed_download_goes_on_where_it_ended() {
        let (_dir, store, asked) = store(b"world");
        for folder in ["one", "two"] {
            fs::create_dir_all(store.dir().join(folder)).unwrap();
        }
        fs::write(store.dir().join("one/a"), "hello").unwrap();
        fs::write(store.dir().join("two/b.part"), "wor").unwrap();
        store.download(&Progress::default()).unwrap();
        assert!(store.is_installed());
        assert_eq!(*asked.lock().unwrap(), ["/y/b 3"]);
    }

    #[test]
    fn a_cut_or_cancelled_download_is_not_installed() {
        let (_dir, store, _) = store(b"wor");
        let result = store.download(&Progress::default());
        assert!(matches!(result, Err(VoiceError::Network(_))));
        let progress = Progress::default();
        progress.cancelled.store(true, Ordering::Relaxed);
        assert_eq!(store.download(&progress), Err(VoiceError::Cancelled));
        assert!(!store.is_installed());
    }
}
