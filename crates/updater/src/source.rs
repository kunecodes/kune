use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use semver::Version;
use settings::UpdateChannel;
use sha2::{Digest, Sha256};

use crate::{
    Release, UpdateError,
    manifest::{MANIFEST, Manifest, ManifestFile, SIGNATURE, target},
    release::{self, GithubRelease},
};

// Set these when building to try updates from another repository, with another key.
const REPO: &str = match option_env!("KUNE_UPDATE_REPO") {
    Some(repo) => repo,
    None => "kunecodes/kune",
};
const PUBLIC_KEY: &str = match option_env!("KUNE_UPDATE_PUBLIC_KEY") {
    Some(key) => key,
    None => "2NrQ1MbiIKQ1oGVpGksvu1M7naABeafwnrY/jAjdMBY=",
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
// Of a whole body; `Updater` notices a download that stands still long before.
const BODY_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const MAX_SMALL: u64 = 8 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

// Where releases come from. Blocking: use it off the main thread.
#[derive(Clone)]
pub(crate) struct Source {
    agent: ureq::Agent,
    releases: String,
    key: String,
}

// Shared with the thread that downloads.
#[derive(Default)]
pub(crate) struct Progress {
    pub received: AtomicU64,
    // 0 until it's known.
    pub total: AtomicU64,
    pub verifying: AtomicBool,
    pub cancelled: AtomicBool,
}

impl Progress {
    pub fn check(&self) -> Result<(), UpdateError> {
        match self.cancelled.load(Ordering::Relaxed) {
            true => Err(UpdateError::Cancelled),
            false => Ok(()),
        }
    }
}

impl Source {
    pub fn github() -> Self {
        let releases = format!("https://api.github.com/repos/{REPO}/releases?per_page=100");
        Self::new(releases, PUBLIC_KEY.into())
    }

    // ring rather than aws-lc-rs, as in `account::Api`.
    #[allow(deprecated)]
    pub fn new(releases: String, key: String) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        let agent = ureq::Agent::config_builder()
            .https_only(releases.starts_with("https:"))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .user_agent("kune")
            .tls_config(tls)
            .build()
            .into();
        Self {
            agent,
            releases,
            key,
        }
    }

    pub fn newest(&self, channel: UpdateChannel) -> Result<Option<Release>, UpdateError> {
        let bytes = self.small(&self.releases)?;
        let releases: Vec<GithubRelease> = serde_json::from_slice(&bytes)
            .map_err(|error| UpdateError::Protocol(error.to_string()))?;
        Ok(release::newest(releases, channel, &target()))
    }

    // Leaves the verified archive at `to`.
    pub fn download(
        &self,
        release: &Release,
        to: &Path,
        progress: &Progress,
    ) -> Result<(), UpdateError> {
        let file = self.signed_file(release)?;
        progress.check()?;
        progress.total.store(file.size, Ordering::Relaxed);
        let mut response = self.get(url(release, &file.name)?)?;
        let mut body = response.body_mut().as_reader();
        let mut out = File::create(to).map_err(UpdateError::install)?;
        let mut hash = Sha256::new();
        let mut received = 0;
        let mut chunk = vec![0; CHUNK];
        loop {
            let read = body
                .read(&mut chunk)
                .map_err(|error| UpdateError::Network(error.to_string()))?;
            progress.check()?;
            if read == 0 {
                break;
            }
            received += read as u64;
            if received > file.size {
                return Err(UpdateError::Signature);
            }
            hash.update(&chunk[..read]);
            out.write_all(&chunk[..read])
                .map_err(UpdateError::install)?;
            progress.received.store(received, Ordering::Relaxed);
        }
        if received < file.size {
            return Err(UpdateError::Network("the connection was cut".into()));
        }
        progress.verifying.store(true, Ordering::Relaxed);
        out.sync_all().map_err(UpdateError::install)?;
        match hex::encode(hash.finalize()).eq_ignore_ascii_case(&file.sha256) {
            true => Ok(()),
            false => Err(UpdateError::Signature),
        }
    }

    fn signed_file(&self, release: &Release) -> Result<ManifestFile, UpdateError> {
        let manifest = self.small(url(release, MANIFEST)?)?;
        let signature = self.small(url(release, SIGNATURE)?)?;
        let signature = String::from_utf8(signature).map_err(|_| UpdateError::Signature)?;
        let mut manifest = Manifest::verify(&manifest, &signature, &self.key)?;
        // An older signed release put up again under a newer name.
        if manifest.version != release.version {
            return Err(UpdateError::Signature);
        }
        manifest
            .files
            .remove(&target())
            .ok_or_else(|| UpdateError::Protocol("nothing in it for this system".into()))
    }

    fn small(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        self.get(url)?
            .body_mut()
            .with_config()
            .limit(MAX_SMALL)
            .read_to_vec()
            .map_err(|error| UpdateError::Network(error.to_string()))
    }

    fn get(&self, url: &str) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
        let request = self.agent.get(url).call();
        request.map_err(|error| UpdateError::Network(error.to_string()))
    }
}

fn url<'a>(release: &'a Release, name: &str) -> Result<&'a str, UpdateError> {
    (release.files.get(name).map(String::as_str))
        .ok_or_else(|| UpdateError::Protocol(format!("{name} is missing")))
}

pub(crate) fn release_page(version: &Version) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{version}")
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, io::BufRead, io::BufReader, net::TcpListener, thread};

    use base64::{Engine, prelude::BASE64_STANDARD};
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    const BODY: &[u8] = b"the new version";

    // Serves these files until the test ends.
    fn serve(files: HashMap<String, Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let path = request.split(' ').nth(1).unwrap();
                let (status, body) = match files.get(path) {
                    Some(body) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b""[..]),
                };
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
        });
        address
    }

    // What downloading it comes to, when the manifest says `version` and `size`, and is for
    // `BODY` while the file is `body`.
    fn download(version: &str, size: usize, body: &[u8]) -> Result<Vec<u8>, UpdateError> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let encode = |bytes: &[u8]| BASE64_STANDARD.encode(bytes);
        let sha256 = hex::encode(Sha256::digest(BODY));
        let target = target();
        let manifest = format!(
            r#"{{"version":"{version}","files":{{"{target}":{{"name":"app","size":{size},"sha256":"{sha256}"}}}}}}"#
        );
        let signature = encode(pair.sign(manifest.as_bytes()).as_ref());
        let address = serve(HashMap::from([
            ("/app".into(), body.to_vec()),
            ("/update.json".into(), manifest.into_bytes()),
            ("/update.json.sig".into(), signature.into_bytes()),
        ]));
        let source = Source::new(
            format!("{address}/releases"),
            encode(pair.public_key().as_ref()),
        );
        let files =
            ["app", MANIFEST, SIGNATURE].map(|name| (name.to_owned(), format!("{address}/{name}")));
        let release = Release {
            version: Version::new(0, 2, 0),
            notes: String::new(),
            page: String::new(),
            files: files.into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("archive");
        source.download(&release, &to, &Progress::default())?;
        Ok(std::fs::read(to).unwrap())
    }

    #[test]
    fn only_the_signed_file_is_taken() {
        let size = BODY.len();
        assert_eq!(download("0.2.0", size, BODY).unwrap(), BODY);
        assert_eq!(
            download("0.2.0", size, b"the bad version"),
            Err(UpdateError::Signature)
        );
        assert_eq!(download("0.1.0", size, BODY), Err(UpdateError::Signature));
        assert_eq!(
            download("0.2.0", size - 1, BODY),
            Err(UpdateError::Signature)
        );
        assert!(matches!(
            download("0.2.0", size + 1, BODY),
            Err(UpdateError::Network(_))
        ));
    }

    #[test]
    fn a_missing_page_is_an_error() {
        let address = serve(HashMap::new());
        let source = Source::new(format!("{address}/releases"), String::new());
        assert!(matches!(
            source.newest(UpdateChannel::Stable),
            Err(UpdateError::Network(_))
        ));
    }
}
