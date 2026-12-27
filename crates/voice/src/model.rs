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

// NVIDIA's Nemotron Speech Streaming 0.6B, English, in steps of 160 ms. Another model gets another
// `NAME`, so what's there of this one doesn't pass for it.
const NAME: &str = "nemotron-en-0.6b-160ms";
const URL: &str = "https://huggingface.co/csukuangfj2/sherpa-onnx-nemotron-speech-streaming-en-0.6b-160ms-int8-2026-04-25/resolve/237e551abd7a411ef92d3595454d9f6ab5fe7d6c";

pub(crate) struct ModelFile {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub(crate) const ENCODER: &str = "encoder.int8.onnx";
pub(crate) const DECODER: &str = "decoder.int8.onnx";
pub(crate) const JOINER: &str = "joiner.int8.onnx";
pub(crate) const TOKENS: &str = "tokens.txt";

const FILES: &[ModelFile] = &[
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
];

pub const SIZE: u64 = {
    let (mut size, mut i) = (0, 0);
    while i < FILES.len() {
        size += FILES[i].size;
        i += 1;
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

// Where the model is, and where it comes from. Blocking: use it off the main thread.
#[derive(Clone)]
pub(crate) struct Store {
    dir: PathBuf,
    url: String,
    files: &'static [ModelFile],
}

impl Store {
    pub fn new() -> Self {
        Self::at(paths::speech_models_dir().join(NAME), URL.into(), FILES)
    }

    fn at(dir: PathBuf, url: String, files: &'static [ModelFile]) -> Self {
        Self { dir, url, files }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    // A file only gets its name once it's whole and checked.
    pub fn is_installed(&self) -> bool {
        self.files.iter().all(|file| self.has(file))
    }

    fn has(&self, file: &ModelFile) -> bool {
        size(&self.dir.join(file.name)) == Some(file.size)
    }

    pub fn remove(&self) -> Result<(), VoiceError> {
        match fs::remove_dir_all(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(disk(error)),
            _ => Ok(()),
        }
    }

    // Goes on where one that failed ended.
    pub fn download(&self, progress: &Progress) -> Result<(), VoiceError> {
        fs::create_dir_all(&self.dir).map_err(disk)?;
        let agent = agent(self.url.starts_with("https:"));
        let mut before = 0;
        for file in self.files {
            if !self.has(file) {
                self.fetch(&agent, file, before, progress)?;
            }
            before += file.size;
            progress.received.store(before, Ordering::Relaxed);
        }
        Ok(())
    }

    fn fetch(
        &self,
        agent: &ureq::Agent,
        file: &ModelFile,
        before: u64,
        progress: &Progress,
    ) -> Result<(), VoiceError> {
        let part = self.dir.join(format!("{}.part", file.name));
        let mut hash = Sha256::new();
        let mut received = match size(&part) {
            Some(size) if size <= file.size => read_into(&part, &mut hash, progress)?,
            _ => 0,
        };
        if received < file.size {
            let mut request = agent.get(format!("{}/{}", self.url, file.name));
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
        fs::rename(&part, self.dir.join(file.name)).map_err(disk)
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

    const GOOD: &[ModelFile] = &[
        ModelFile {
            name: "a",
            size: 5,
            sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        },
        ModelFile {
            name: "b",
            size: 5,
            sha256: "486ea46224d1bb4fb680f34f7c9ad96a8f24ec88be73ea8e5a6c65260e9cb8a7",
        },
    ];

    // Serves "hello" at /a and `b` at /b, and notes what's asked for.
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
                let body = if path == "/a" { b"hello" } else { b };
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
            assert!(!store.dir().join("b.part").exists());
        }
    }

    #[test]
    fn a_failed_download_goes_on_where_it_ended() {
        let (_dir, store, asked) = store(b"world");
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.dir().join("a"), "hello").unwrap();
        fs::write(store.dir().join("b.part"), "wor").unwrap();
        store.download(&Progress::default()).unwrap();
        assert!(store.is_installed());
        assert_eq!(*asked.lock().unwrap(), ["/b 3"]);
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
