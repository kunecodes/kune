use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use protocol::{
    DirEntry, FileMatch, FileRoot, GitChange, GitStatus, HostMessage, MAX_FILE_TEXT, Reply,
};
use sha2::{Digest, Sha256};
use tokio::{sync::mpsc, task::JoinHandle};

use crate::{HostError, shared::Shared};

const WATCH_DEBOUNCE: Duration = Duration::from_millis(100);
const MAX_CHANGES: usize = 10_000;
// A project can be a whole home folder.
const FIND_TIME: Duration = Duration::from_secs(2);

// inotify needs a watch per folder, so on Linux only listed folders are watched. Elsewhere one
// recursive watch on the root is cheap and holds no handles on the subfolders.
const WATCH_LISTED_FOLDERS: bool = cfg!(target_os = "linux");

pub(crate) async fn root(core: &Shared, root: FileRoot) -> Result<PathBuf, HostError> {
    let FileRoot {
        project_id,
        thread_id,
    } = root;
    core.with(move |core| {
        let project = (core.state.projects.iter())
            .find(|p| p.id == project_id)
            .ok_or_else(|| HostError::NotFound(format!("no project {project_id}")))?;
        let Some(thread_id) = thread_id else {
            return Ok(project.root.as_path().to_owned());
        };
        let thread = (core.state.threads.iter())
            .find(|t| t.id == thread_id && t.project_id == project_id)
            .ok_or_else(|| {
                HostError::NotFound(format!("no thread {thread_id} in project {project_id}"))
            })?;
        let root = thread
            .worktree
            .as_ref()
            .map_or(&project.root, |tree| &tree.path);
        Ok(root.as_path().to_owned())
    })
    .await?
}

pub(crate) fn list(root: &Path, path: &str) -> Result<Reply, HostError> {
    let dir = join(root, path)?;
    inside(root, &dir)?;
    let read = |error| io_error(&dir, error);
    let mut entries = Vec::new();
    for item in fs::read_dir(&dir).map_err(read)? {
        let item = item.map_err(read)?;
        if item.file_name() == ".git" {
            continue;
        }
        entries.push(DirEntry {
            name: item.file_name().to_string_lossy().into_owned(),
            directory: item.file_type().map_err(read)?.is_dir(),
            hidden: file_search::is_hidden(&item.file_name(), || item.metadata().ok()),
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_lowercase()));
    Ok(Reply::Entries { entries })
}

pub(crate) fn read(root: &Path, path: &str) -> Result<Reply, HostError> {
    let file = join(root, path)?;
    inside(root, &file)?;
    let failed = |error| io_error(&file, error);
    let metadata = fs::metadata(&file).map_err(failed)?;
    if !metadata.is_file() {
        return Err(HostError::InvalidRequest(format!("{path} is not a file")));
    }
    let mut bytes = Vec::new();
    if metadata.len() <= MAX_FILE_TEXT {
        // It may be growing.
        (fs::File::open(&file).map_err(failed)?)
            .take(MAX_FILE_TEXT + 1)
            .read_to_end(&mut bytes)
            .map_err(failed)?;
    }
    let size = metadata.len().max(bytes.len() as u64);
    let text = match size <= MAX_FILE_TEXT {
        true => decode(&bytes),
        false => None,
    };
    let version = (text.as_ref())
        .filter(|_| !metadata.permissions().readonly())
        .filter(|text| Encoding::of(&bytes).encode(text) == bytes)
        .map(|_| version(&bytes));
    Ok(Reply::File {
        size,
        text,
        version,
    })
}

pub(crate) fn write(
    root: &Path,
    path: &str,
    text: &str,
    over: Option<&str>,
) -> Result<Reply, HostError> {
    // Two clients with the same version can't both write over it.
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);

    let changed = Ok(Reply::Written { version: None });
    let encoded = |encoding: Encoding| {
        let bytes = encoding.encode(text);
        if bytes.len() as u64 > MAX_FILE_TEXT {
            return Err(HostError::InvalidRequest(
                "the file would be too large".into(),
            ));
        }
        if decode(&bytes).as_deref() != Some(text) {
            return Err(HostError::InvalidRequest(
                "the file wouldn't be text anymore".into(),
            ));
        }
        Ok(bytes)
    };
    let (target, mut file, old, new) = match over {
        Some(over) => {
            let target = join(root, path)?;
            inside(root, &target)?;
            let failed = |error| io_error(&target, error);
            // Written in place, so its permissions and links to it stay.
            let mut file = (fs::OpenOptions::new().read(true).write(true))
                .open(&target)
                .map_err(failed)?;
            let mut old = Vec::new();
            (&mut file)
                .take(MAX_FILE_TEXT + 1)
                .read_to_end(&mut old)
                .map_err(failed)?;
            if version(&old) != over {
                return changed;
            }
            let new = encoded(Encoding::of(&old))?;
            (target, file, old, new)
        }
        None => {
            let target = new_entry(root, path)?;
            let new = encoded(Encoding::Utf8)?;
            match create_file(&target) {
                Ok(file) => (target, file, Vec::new(), new),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return changed,
                Err(error) => return Err(io_error(&target, error)),
            }
        }
    };
    if new != old {
        file.rewind()
            .and_then(|()| file.write_all(&new))
            .and_then(|()| file.set_len(new.len() as u64))
            .and_then(|()| file.sync_data())
            .map_err(|error| io_error(&target, error))?;
    }
    Ok(Reply::Written {
        version: Some(version(&new)),
    })
}

fn version(bytes: &[u8]) -> String {
    BASE64_STANDARD.encode(Sha256::digest(bytes))
}

pub(crate) async fn changes(root: &Path) -> Result<Reply, HostError> {
    let found = match git::status(root).await {
        Ok(found) => found,
        // Most likely it's not in a repository.
        Err(error @ git::GitError::Failed { .. }) => {
            tracing::debug!(%error, "couldn't list the changes");
            Vec::new()
        }
        Err(error) => return Err(HostError::InvalidState(error.message())),
    };
    let changes = (found.into_iter().take(MAX_CHANGES))
        .map(|(path, status)| GitChange {
            path,
            status: self::status(status),
        })
        .collect();
    Ok(Reply::Changes { changes })
}

pub(crate) fn status(status: git::Status) -> GitStatus {
    match status {
        git::Status::New => GitStatus::New,
        git::Status::Modified => GitStatus::Modified,
        git::Status::Deleted => GitStatus::Deleted,
    }
}

pub(crate) async fn committed(root: &Path, path: &str) -> Result<Reply, HostError> {
    let file = join(root, path)?;
    let nothing = Ok(Reply::Committed { text: None });
    let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else {
        return nothing;
    };
    inside(root, folder)?;
    // Git has where a link leads, not what's there.
    if file.is_symlink() {
        return nothing;
    }
    // From its own folder, which may be in a repository inside the project's.
    let bytes = match git::committed(folder, &name.to_string_lossy()).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return nothing,
        Err(error) => {
            tracing::debug!(%error, "couldn't read a committed file");
            return nothing;
        }
    };
    Ok(Reply::Committed {
        text: committed_text(&bytes),
    })
}

// `None` for what isn't text or too large.
pub(crate) fn committed_text(bytes: &[u8]) -> Option<String> {
    // Git LFS keeps the file elsewhere.
    let elsewhere = bytes.starts_with(b"version https://git-lfs.github.com/spec/");
    match elsewhere || bytes.len() as u64 > MAX_FILE_TEXT {
        true => None,
        false => decode(bytes),
    }
}

// What `read` gives as its text, or `None` where there's no such file.
pub(crate) fn text(root: &Path, path: &str) -> Result<Option<String>, HostError> {
    // Git has where a link leads, not what's there.
    if !fs::symlink_metadata(join(root, path)?).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(None);
    }
    match read(root, path)? {
        Reply::File { text, .. } => Ok(text),
        _ => Ok(None),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Encoding {
    Utf8,
    Utf8WithBom,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    fn of(bytes: &[u8]) -> Self {
        match bytes {
            [0xff, 0xfe, ..] => Self::Utf16Le,
            [0xfe, 0xff, ..] => Self::Utf16Be,
            [0xef, 0xbb, 0xbf, ..] => Self::Utf8WithBom,
            _ => Self::Utf8,
        }
    }

    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8 => b"",
            Self::Utf8WithBom => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
        }
    }

    fn encode(self, text: &str) -> Vec<u8> {
        let mut bytes = self.bom().to_vec();
        match self {
            Self::Utf8 | Self::Utf8WithBom => bytes.extend(text.as_bytes()),
            Self::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
        }
        bytes
    }
}

// `None` for what isn't text. Bytes that aren't valid in it become `U+FFFD`.
fn decode(bytes: &[u8]) -> Option<String> {
    let encoding = Encoding::of(bytes);
    let bytes = &bytes[encoding.bom().len()..];
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = (bytes.as_chunks().0.iter())
            .map(|pair| unit(*pair))
            .collect();
        Some(String::from_utf16_lossy(&units))
    };
    match encoding {
        Encoding::Utf16Le => return utf16(u16::from_le_bytes),
        Encoding::Utf16Be => return utf16(u16::from_be_bytes),
        Encoding::Utf8 | Encoding::Utf8WithBom => {}
    }
    let control = |byte: &&u8| matches!(byte, 0..=8 | 14..=26 | 28..=31);
    if bytes.contains(&0) || bytes.iter().filter(control).count() > bytes.len() / 10 {
        return None;
    }
    Some(String::from_utf8_lossy(bytes).into_owned())
}

pub(crate) fn search(root: &Path, query: &str, show_hidden: bool) -> Reply {
    let found = file_search::find(root, query, show_hidden, || false);
    let matches = (found.paths.iter().zip(found.hidden))
        .map(|(path, hidden)| FileMatch {
            path: relative(path),
            hidden,
        })
        .collect();
    Reply::FileMatches {
        matches,
        truncated: found.truncated,
        incomplete: found.incomplete,
    }
}

// Which files the paths mean. A guess is worse than none here, so it's only what's certain.
pub(crate) fn find(root: &Path, paths: &[String]) -> Reply {
    let mut found: Vec<_> = paths.iter().map(|path| file_at(root, path)).collect();
    let missing: Vec<usize> = (0..paths.len()).filter(|ix| found[*ix].is_none()).collect();
    if !missing.is_empty() {
        let ends: Vec<&str> = missing.iter().map(|ix| paths[*ix].as_str()).collect();
        let deadline = Instant::now() + FIND_TIME;
        let ending = file_search::find_ending(root, &ends, || Instant::now() > deadline);
        for (ix, path) in missing.into_iter().zip(ending) {
            found[ix] = path.as_deref().map(relative);
        }
    }
    Reply::FilesFound { paths: found }
}

fn file_at(root: &Path, path: &str) -> Option<String> {
    let file = join(root, path).ok()?;
    if !fs::metadata(&file).ok()?.is_file() {
        return None;
    }
    let real = file.canonicalize().ok()?;
    let real = relative(real.strip_prefix(root.canonicalize().ok()?).ok()?);
    // The disk may not care about case, but whoever compares paths does. Through a link inside
    // the root it's another path altogether.
    Some(match real.eq_ignore_ascii_case(path) {
        true => real,
        false => path.to_owned(),
    })
}

// One that may not be there yet, nor the folders it's in.
fn new_entry(root: &Path, path: &str) -> Result<PathBuf, HostError> {
    let target = entry(root, path)?;
    let existing = (target.ancestors())
        .find(|dir| fs::symlink_metadata(dir).is_ok())
        .unwrap_or(root);
    inside(root, existing)?;
    Ok(target)
}

fn create_file(target: &Path) -> io::Result<fs::File> {
    target.parent().map_or(Ok(()), fs::create_dir_all)?;
    (fs::OpenOptions::new().write(true).create_new(true)).open(target)
}

pub(crate) fn create(root: &Path, path: &str, directory: bool) -> Result<Reply, HostError> {
    let target = new_entry(root, path)?;
    let made = match directory {
        true => fs::create_dir_all(&target),
        false => create_file(&target).map(drop),
    };
    made.map_err(|error| io_error(&target, error))?;
    Ok(Reply::Ok)
}

pub(crate) fn rename(root: &Path, path: &str, name: &str) -> Result<Reply, HostError> {
    let from = entry(root, path)?;
    if !is_name(name) {
        return Err(HostError::InvalidRequest(format!("{name} is not a name")));
    }
    let to = from.with_file_name(name);
    // A case-only rename finds the old name on case-insensitive file systems.
    let same =
        (from.file_name()).is_some_and(|old| old.to_string_lossy().eq_ignore_ascii_case(name));
    if !same && fs::symlink_metadata(&to).is_ok() {
        return Err(HostError::InvalidState(format!("{name} already exists")));
    }
    fs::rename(&from, &to).map_err(|error| io_error(&from, error))?;
    Ok(Reply::Ok)
}

pub(crate) fn trash(root: &Path, path: &str) -> Result<Reply, HostError> {
    let target = entry(root, path)?;
    fs::symlink_metadata(&target).map_err(|error| io_error(&target, error))?;
    ::trash::delete(&target).map_err(|error| {
        HostError::InvalidState(format!("couldn't trash {}: {error}", target.display()))
    })?;
    Ok(Reply::Ok)
}

// An entry inside the root, not the root itself; its folder must really be inside it.
fn entry(root: &Path, path: &str) -> Result<PathBuf, HostError> {
    let target = join(root, path)?;
    let parent = (target.parent())
        .filter(|_| target != root)
        .ok_or_else(|| {
            HostError::InvalidRequest("the project's own folder can't be changed here".into())
        })?;
    if fs::symlink_metadata(parent).is_ok() {
        inside(root, parent)?;
    }
    Ok(target)
}

// Only names between the slashes: no `..`, roots or drive prefixes.
fn join(root: &Path, path: &str) -> Result<PathBuf, HostError> {
    let mut joined = root.to_owned();
    for name in path.split('/').filter(|name| !name.is_empty()) {
        if !is_name(name) {
            return Err(HostError::InvalidRequest(format!(
                "{path} is not a path inside the project"
            )));
        }
        joined.push(name);
    }
    Ok(joined)
}

fn is_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    )
}

// Symlinks may point anywhere; where they lead must still be inside the root.
fn inside(root: &Path, path: &Path) -> Result<(), HostError> {
    let real = |path: &Path| path.canonicalize().map_err(|error| io_error(path, error));
    if real(path)?.starts_with(real(root)?) {
        Ok(())
    } else {
        Err(HostError::Forbidden(format!(
            "{} leads outside the project",
            path.display()
        )))
    }
}

fn relative(path: &Path) -> String {
    let names: Vec<_> = (path.components())
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    names.join("/")
}

fn io_error(path: &Path, error: io::Error) -> HostError {
    let message = format!("{}: {error}", path.display());
    match error.kind() {
        io::ErrorKind::NotFound => HostError::NotFound(message),
        io::ErrorKind::PermissionDenied => HostError::Forbidden(message),
        _ => HostError::InvalidState(message),
    }
}

// A connection's watch on one root, sending `FilesChanged` until dropped.
pub(crate) struct Watch {
    root: PathBuf,
    watcher: RecommendedWatcher,
    forward: JoinHandle<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.forward.abort();
    }
}

impl Watch {
    pub(crate) fn start(
        file_root: FileRoot,
        root: PathBuf,
        tx: mpsc::Sender<HostMessage>,
    ) -> Result<Watch, notify::Error> {
        let (events_tx, mut events) = mpsc::unbounded_channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = events_tx.send(event);
        })?;
        let mode = match WATCH_LISTED_FOLDERS {
            true => RecursiveMode::NonRecursive,
            false => RecursiveMode::Recursive,
        };
        watcher.watch(&root, mode)?;
        // Some watchers report the real path, which differs when the root goes through a link.
        let bases: Vec<PathBuf> = [Some(root.clone()), root.canonicalize().ok()]
            .into_iter()
            .flatten()
            .collect();
        let forward = tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                let mut changes = Changes::default();
                changes.add(event);
                tokio::time::sleep(WATCH_DEBOUNCE).await;
                while let Ok(event) = events.try_recv() {
                    changes.add(event);
                }
                let paths: Vec<String> = (changes.paths.iter())
                    .filter_map(|path| bases.iter().find_map(|base| path.strip_prefix(base).ok()))
                    .map(relative)
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                if paths.is_empty() && !changes.rescan {
                    continue;
                }
                let message = HostMessage::FilesChanged {
                    root: file_root,
                    paths,
                    rescan: changes.rescan,
                };
                if tx.send(message).await.is_err() {
                    return;
                }
            }
        });
        Ok(Watch {
            root,
            watcher,
            forward,
        })
    }

    pub(crate) fn listed(&mut self, path: &str) {
        if !WATCH_LISTED_FOLDERS {
            return;
        }
        if let Ok(dir) = join(&self.root, path)
            && dir != self.root
            && let Err(error) = self.watcher.watch(&dir, RecursiveMode::NonRecursive)
        {
            tracing::debug!(?dir, %error, "couldn't watch a folder");
        }
    }
}

#[derive(Default)]
struct Changes {
    paths: HashSet<PathBuf>,
    rescan: bool,
}

impl Changes {
    fn add(&mut self, event: notify::Result<notify::Event>) {
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                tracing::debug!(%error, "file watcher error");
                self.rescan = true;
                return;
            }
        };
        if event.need_rescan() {
            self.rescan = true;
        }
        if matches!(
            event.kind,
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))
        ) {
            return;
        }
        self.paths.extend(event.paths);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_root() {
        let root = Path::new("/project");
        assert_eq!(join(root, "").unwrap(), root);
        assert_eq!(
            join(root, "src/lib.rs").unwrap(),
            root.join("src").join("lib.rs")
        );
        for path in ["..", "src/../../etc", "./src", "/etc/../.."] {
            assert!(join(root, path).is_err(), "{path}");
        }
        assert_eq!(join(root, "C:").is_err(), cfg!(windows));
        assert!(!is_name("a/b"));
        assert!(!is_name(".."));
        assert!(is_name(".env"));
    }

    #[test]
    fn text_is_told_from_binary() {
        let text = |bytes: &[u8]| decode(bytes);
        assert_eq!(text(b"").as_deref(), Some(""));
        assert_eq!(text(b"\xef\xbb\xbfhi\r\n").as_deref(), Some("hi\r\n"));
        assert_eq!(text("ä 日本".as_bytes()).as_deref(), Some("ä 日本"));
        assert_eq!(text(b"caf\xe9").as_deref(), Some("caf\u{fffd}"));
        assert_eq!(text(b"\xff\xfeh\0i\0").as_deref(), Some("hi"));
        assert_eq!(text(b"\xfe\xff\0h\0i").as_deref(), Some("hi"));
        assert_eq!(
            text(b"\x1b[31mred\x1b[0m").as_deref(),
            Some("\x1b[31mred\x1b[0m")
        );
        assert_eq!(text(b"\x89PNG\r\n\x1a\n\0\0"), None);
        assert_eq!(text(b"\x01\x02\x03\x04"), None);
    }

    #[test]
    fn writing_keeps_the_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a.txt");
        let state = || match read(root, "a.txt").unwrap() {
            Reply::File { text, version, .. } => (text.unwrap(), version),
            reply => panic!("{reply:?}"),
        };
        for (old, new) in [
            (&b"a\r\n"[..], &b"\xc3\xa4b\r\n"[..]),
            (b"", b"\xc3\xa4b\r\n"),
            (b"\xef\xbb\xbfa longer one", b"\xef\xbb\xbf\xc3\xa4b\r\n"),
            (b"\xff\xfea\0", b"\xff\xfe\xe4\0b\0\r\0\n\0"),
            (b"\xfe\xff\0a", b"\xfe\xff\0\xe4\0b\0\r\0\n"),
        ] {
            fs::write(&file, old).unwrap();
            let (_, over) = state();
            let written = write(root, "a.txt", "äb\r\n", over.as_deref()).unwrap();
            assert_eq!(fs::read(&file).unwrap(), new);
            let (text, version) = state();
            assert_eq!(text, "äb\r\n");
            assert!(version.is_some());
            assert_eq!(written, Reply::Written { version });
        }
        // Writing these would lose what couldn't be read.
        for bytes in [&b"caf\xe9"[..], b"\xff\xfea", b"\xff\xfe\x00\xd8"] {
            fs::write(&file, bytes).unwrap();
            assert_eq!(state().1, None);
        }
        fs::write(&file, "a").unwrap();
        let (_, over) = state();
        assert!(write(root, "a.txt", "\0", over.as_deref()).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"a");
    }

    #[test]
    fn relative_paths_use_slashes() {
        assert_eq!(relative(&Path::new("src").join("lib.rs")), "src/lib.rs");
        assert_eq!(relative(Path::new("")), "");
    }
}
