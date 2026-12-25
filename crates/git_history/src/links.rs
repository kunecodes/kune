use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use protocol::GitRepository;

// What a path in a URL can't have as it is, except the `/` between names.
const PATH: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

// A repository's pages on GitHub.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct GitHub(String);

impl GitHub {
    pub fn of(repository: &GitRepository) -> Option<Self> {
        let url = repository.url.as_ref()?;
        (url.starts_with("https://github.com/")).then(|| Self(url.clone()))
    }

    pub fn repository(&self) -> &str {
        &self.0
    }

    pub fn commit(&self, id: &str) -> String {
        format!("{}/commit/{id}", self.0)
    }

    pub fn file(&self, id: &str, path: &str) -> String {
        format!("{}/blob/{id}/{}", self.0, utf8_percent_encode(path, PATH))
    }

    pub fn pull_request(&self, number: u32) -> String {
        format!("{}/pull/{number}", self.0)
    }
}

// The one a commit's subject names as GitHub writes it when merging or squashing.
pub(crate) fn pull_request(subject: &str) -> Option<u32> {
    let number = match subject.strip_prefix("Merge pull request #") {
        Some(rest) => rest.split(' ').next()?,
        None => subject.trim_end().strip_suffix(')')?.rsplit_once("(#")?.1,
    };
    number.parse().ok()
}
