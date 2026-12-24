use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use crate::{GitError, Head, Status, head, run, run_raw};

const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s";
const FIELDS: usize = 6;
const WEEK: i64 = 7 * 24 * 60 * 60;
// Windows takes 32,767 characters in a command line, and an ID is 40, or 64 with SHA-256.
const IDS_AT_ONCE: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ref {
    // With its remote, for a remote branch: `origin/main`.
    pub name: String,
    pub kind: RefKind,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    // In Unix seconds.
    pub authored_at: i64,
    pub refs: Vec<Ref>,
    pub subject: String,
    // There are remote branches, and it's in none of them.
    pub unpushed: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CommitFile {
    // From the repository's top, with `/` between names.
    pub path: String,
    // What it was called before, if it was renamed.
    pub from: Option<String>,
    pub status: Status,
    // Added and removed. `None` if it isn't text.
    pub lines: Option<(u32, u32)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Repository {
    pub head: Head,
    // The folder's path in it, ending in `/`, or empty at its top.
    pub prefix: String,
    // The remote's page, `https://github.com/owner/name`, if it's on a server.
    pub url: Option<String>,
    // Commits the branch has over its upstream, and the other way around.
    pub upstream: Option<(u32, u32)>,
    pub last: Option<Commit>,
    // Commits in each of the last weeks, the latest one last.
    pub weeks: Vec<u32>,
}

// Where a log starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tips<'a> {
    Head,
    // A local one, or a remote one with its remote.
    Branch(&'a str),
    // Every branch, the remotes' too.
    All,
}

pub async fn repository(path: &Path, weeks: usize, now: i64) -> Result<Repository, GitError> {
    let head = head(path).await?;
    let prefix = run(path, &["rev-parse", "--show-prefix"]).await?;
    let remotes = run(path, &["remote", "-v"]).await?;
    let upstream = run(
        path,
        &[
            "rev-list",
            "--left-right",
            "--count",
            "HEAD...@{upstream}",
            "--",
        ],
    );
    let upstream = (upstream.await.ok()).and_then(|counts| {
        let (ahead, behind) = counts.split_once('\t')?;
        Some((ahead.parse().ok()?, behind.parse().ok()?))
    });
    let mut found = Repository {
        head,
        prefix,
        url: remote_url(&remotes),
        upstream,
        last: None,
        weeks: vec![0; weeks],
    };
    if found.head.commit.is_none() {
        return Ok(found);
    }
    found.last = log(path, Tips::Head, 0, 1).await?.pop();
    let since = format!("--since={}", now - WEEK * weeks as i64);
    let times = run(path, &["log", "--format=%ct", &since, "HEAD", "--"]).await?;
    for time in times.lines().filter_map(|time| time.parse::<i64>().ok()) {
        let ago = ((now - time).max(0) / WEEK) as usize;
        if ago < weeks {
            found.weeks[weeks - 1 - ago] += 1;
        }
    }
    Ok(found)
}

// Children before their parents, with a branch's commits together. None before the first commit.
pub async fn log(
    path: &Path,
    tips: Tips<'_>,
    skip: u32,
    limit: u32,
) -> Result<Vec<Commit>, GitError> {
    let (skip, limit) = (format!("--skip={skip}"), format!("--max-count={limit}"));
    let tips = resolve(path, tips).await?;
    let mut commits = read(path, &["--topo-order", &skip, &limit], &tips).await?;
    mark_unpushed(path, &mut commits).await?;
    Ok(commits)
}

// By message, author or the start of an ID, the latest first.
pub async fn search_log(
    path: &Path,
    tips: Tips<'_>,
    query: &str,
    limit: u32,
) -> Result<Vec<Commit>, GitError> {
    let tips = resolve(path, tips).await?;
    let max = format!("--max-count={limit}");
    let (message, author) = (format!("--grep={query}"), format!("--author={query}"));
    let ignoring_case = ["-i", "--fixed-strings", max.as_str()];
    let mut commits = read(path, &[&ignoring_case[..], &[&message]].concat(), &tips).await?;
    commits.extend(read(path, &[&ignoring_case[..], &[&author]].concat(), &tips).await?);
    commits.sort_by_key(|commit| std::cmp::Reverse(commit.authored_at));
    if is_id(query) {
        let rev = format!("{query}^{{commit}}");
        if let Ok(id) = run(path, &["rev-parse", "--verify", "--quiet", &rev]).await {
            commits.splice(0..0, read(path, &["--max-count=1"], &[id]).await?);
        }
    }
    let mut seen = HashSet::new();
    commits.retain(|commit| seen.insert(commit.id.clone()));
    commits.truncate(limit as usize);
    mark_unpushed(path, &mut commits).await?;
    Ok(commits)
}

// Its whole message, and the files it changed; a merge's against its first parent.
pub async fn commit(path: &Path, id: &str) -> Result<(String, Vec<CommitFile>), GitError> {
    let id = checked_id(id)?;
    let args = [
        "log",
        "--max-count=1",
        "--no-show-signature",
        "--format=%P%x00%B",
        id,
        "--",
    ];
    let found = run(path, &args).await?;
    let (parents, message) = found.split_once('\0').unwrap_or_default();
    let mut args = vec!["diff-tree", "-r", "-M", "-z", "--raw", "--numstat"];
    match parents.split_once(' ') {
        Some((first, _)) => args.extend([first, id]),
        None => args.extend(["--root", "--no-commit-id", id]),
    }
    let listed = run_raw(path, &args).await?;
    Ok((message.trim().to_owned(), files(&listed)))
}

// A file before and after a commit, by its path from the repository's top. `None` where it isn't
// there.
pub async fn file_in_commit(
    path: &Path,
    id: &str,
    file: &str,
    from: Option<&str>,
) -> Result<[Option<Vec<u8>>; 2], GitError> {
    let id = checked_id(id)?;
    let old = format!("{id}^1:{}", from.unwrap_or(file));
    let new = format!("{id}:{file}");
    Ok([blob(path, &old).await?, blob(path, &new).await?])
}

pub(crate) async fn blob(path: &Path, name: &str) -> Result<Option<Vec<u8>>, GitError> {
    match run_raw(path, &["cat-file", "blob", name]).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(GitError::Failed { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn resolve(path: &Path, tips: Tips<'_>) -> Result<Vec<String>, GitError> {
    let owned = |tips: &[&str]| tips.iter().map(|tip| (*tip).to_owned()).collect();
    let has_commit = head(path).await?.commit.is_some();
    Ok(match tips {
        Tips::Head if has_commit => owned(&["HEAD"]),
        Tips::Head => Vec::new(),
        Tips::All if has_commit => owned(&["--branches", "--remotes", "HEAD"]),
        Tips::All => owned(&["--branches", "--remotes"]),
        Tips::Branch(name) => {
            // By its full name, as a tag may have the short one.
            let commit = |place: &str| format!("refs/{place}/{name}^{{commit}}");
            let (local, remote) = (commit("heads"), commit("remotes"));
            let id = match run(path, &["rev-parse", "--verify", &local]).await {
                Ok(id) => id,
                Err(_) => run(path, &["rev-parse", "--verify", &remote]).await?,
            };
            vec![id]
        }
    })
}

async fn read(path: &Path, args: &[&str], tips: &[String]) -> Result<Vec<Commit>, GitError> {
    if tips.is_empty() {
        return Ok(Vec::new());
    }
    // The user's config could add signatures to it.
    let mut all = vec![
        "log",
        "-z",
        "--no-show-signature",
        "--decorate=full",
        FORMAT,
    ];
    all.extend(args);
    all.extend(tips.iter().map(String::as_str));
    all.push("--");
    let listed = String::from_utf8_lossy(&run_raw(path, &all).await?).into_owned();
    let fields: Vec<&str> = listed.split('\0').collect();
    Ok((fields.as_chunks::<FIELDS>().0.iter())
        .map(|fields| Commit {
            id: fields[0].to_owned(),
            parents: fields[1].split_whitespace().map(str::to_owned).collect(),
            author: fields[2].to_owned(),
            authored_at: fields[3].parse().unwrap_or_default(),
            refs: fields[4].split(", ").filter_map(reference).collect(),
            subject: fields[5].to_owned(),
            unpushed: false,
        })
        .collect())
}

fn reference(name: &str) -> Option<Ref> {
    let name = name.strip_prefix("HEAD -> ").unwrap_or(name);
    let name = name.strip_prefix("tag: ").unwrap_or(name);
    let kinds = [
        ("refs/heads/", RefKind::Branch),
        ("refs/remotes/", RefKind::Remote),
        ("refs/tags/", RefKind::Tag),
    ];
    let (name, kind) =
        (kinds.into_iter()).find_map(|(prefix, kind)| Some((name.strip_prefix(prefix)?, kind)))?;
    // `origin/HEAD` only points at another one.
    let points = kind == RefKind::Remote && name.ends_with("/HEAD");
    (!points).then(|| Ref {
        name: name.to_owned(),
        kind,
    })
}

async fn mark_unpushed(path: &Path, commits: &mut [Commit]) -> Result<(), GitError> {
    let remotes = ["for-each-ref", "--count=1", "refs/remotes"];
    if commits.is_empty() || run(path, &remotes).await?.is_empty() {
        return Ok(());
    }
    for commits in commits.chunks_mut(IDS_AT_ONCE) {
        let mut args = vec!["rev-list"];
        args.extend(commits.iter().map(|commit| commit.id.as_str()));
        args.extend(["--not", "--remotes", "--"]);
        let listed = run(path, &args).await?;
        let unpushed: HashSet<&str> = listed.lines().collect();
        for commit in commits {
            commit.unpushed = unpushed.contains(commit.id.as_str());
        }
    }
    Ok(())
}

// Every file's `:<modes> <blobs> <letter>` entry first, then its counts, each followed by its
// path, or by two for a rename.
pub(crate) fn files(listed: &[u8]) -> Vec<CommitFile> {
    let listed = String::from_utf8_lossy(listed);
    let mut parts = listed.split('\0');
    let mut files: Vec<CommitFile> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    while let Some(entry) = parts.next() {
        if let Some(entry) = entry.strip_prefix(':') {
            let letter = entry.rsplit(' ').next().unwrap_or_default();
            let renamed = letter.starts_with('R');
            let from = if renamed { parts.next() } else { None };
            let Some(path) = parts.next() else {
                break;
            };
            places.insert(path, files.len());
            files.push(CommitFile {
                path: path.to_owned(),
                from: from.map(str::to_owned),
                status: match letter.chars().next() {
                    Some('A') => Status::New,
                    Some('D') => Status::Deleted,
                    _ => Status::Modified,
                },
                lines: None,
            });
            continue;
        }
        let mut counts = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (counts.next(), counts.next(), counts.next())
        else {
            continue;
        };
        let path = match path {
            "" => parts.nth(1).unwrap_or_default(),
            path => path,
        };
        if let Some(ix) = places.get(path) {
            files[*ix].lines = added.parse().ok().zip(removed.parse().ok());
        }
    }
    files
}

// Git would take anything else for an option, a range or another object.
fn checked_id(id: &str) -> Result<&str, GitError> {
    match is_id(id) {
        true => Ok(id),
        false => Err(GitError::CommitId(id.to_owned())),
    }
}

fn is_id(id: &str) -> bool {
    (4..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// From `git remote -v`: `origin`'s, or else the first one's.
fn remote_url(remotes: &str) -> Option<String> {
    let urls: Vec<(&str, &str)> = (remotes.lines())
        .filter_map(|line| {
            let (name, url) = line.split_once('\t')?;
            Some((name, url.strip_suffix(" (fetch)")?))
        })
        .collect();
    let origin = urls.iter().find(|(name, _)| *name == "origin");
    page(origin.or(urls.first())?.1)
}

// Leaves out the user and password a remote can have in it.
fn page(remote: &str) -> Option<String> {
    let (server, path) = match remote.split_once("://") {
        Some(("https" | "http" | "ssh" | "git", rest)) => rest.split_once('/')?,
        Some(_) => return None,
        // `git@github.com:owner/name`, but not `C:/folder`.
        None => (remote.split_once(':'))
            .filter(|(server, _)| server.len() > 1 && !server.contains(['/', '\\']))?,
    };
    let host = server.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| format!("https://{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{git, repo};

    fn subjects(commits: &[Commit]) -> Vec<&str> {
        (commits.iter())
            .map(|commit| commit.subject.as_str())
            .collect()
    }

    async fn commit_file(dir: &Path, name: &str, text: &str, message: &str) {
        std::fs::write(dir.join(name), text).unwrap();
        git(dir, &["add", "."]).await;
        git(dir, &["commit", "-q", "-m", message]).await;
    }

    #[tokio::test]
    async fn a_log_has_every_field_and_comes_in_pages() {
        let dir = repo().await;
        let path = dir.path();
        commit_file(path, "b.txt", "b", "two: ä, “b”\n\nMore about it").await;
        git(path, &["tag", "v1"]).await;
        // As the branch, which has to be found all the same.
        git(path, &["tag", "main", "HEAD~1"]).await;

        let all = log(path, Tips::Head, 0, 10).await.unwrap();
        assert_eq!(subjects(&all), ["two: ä, “b”", "one"]);
        assert_eq!(all[0].parents, [all[1].id.clone()]);
        assert!(all[1].parents.is_empty());
        assert_eq!(all[0].author, "t");
        assert!(all[0].authored_at > 1_700_000_000);
        assert!(!all[0].unpushed, "there's nowhere to push it");
        let refs = [("main", RefKind::Branch), ("v1", RefKind::Tag)].map(|(name, kind)| Ref {
            name: name.into(),
            kind,
        });
        for reference in refs {
            assert!(all[0].refs.contains(&reference), "{reference:?}");
        }
        assert_eq!(log(path, Tips::Head, 1, 1).await.unwrap(), all[1..]);
        assert_eq!(log(path, Tips::Branch("main"), 0, 9).await.unwrap(), all);
        for name in ["nope", "", "--all", "main..v1"] {
            let error = log(path, Tips::Branch(name), 0, 9).await.unwrap_err();
            assert_eq!(error.message(), "That branch doesn’t exist anymore");
        }
    }

    #[tokio::test]
    async fn a_long_log_fits_in_a_command() {
        let dir = repo().await;
        let path = dir.path();
        git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]).await;
        let mut stream = String::from("reset refs/heads/main\nfrom refs/remotes/origin/main\n\n");
        for n in 0..1000 {
            let who = "t <t@example.com> 1790000000 +0000";
            stream += &format!("commit refs/heads/main\ncommitter {who}\ndata 1\nx\n");
            stream += &format!("M 100644 inline n.txt\ndata <<E\n{n}\nE\n\n");
        }
        let file = path.join("stream");
        std::fs::write(&file, stream).unwrap();
        let done = std::process::Command::new("git")
            .args(["fast-import", "--quiet"])
            .current_dir(path)
            .stdin(std::fs::File::open(&file).unwrap())
            .status()
            .unwrap();
        assert!(done.success());
        let found = log(path, Tips::Head, 0, 2000).await.unwrap();
        assert_eq!(found.len(), 1001);
        let unpushed = found.iter().filter(|commit| commit.unpushed).count();
        assert_eq!(unpushed, 1000);
    }

    #[tokio::test]
    async fn a_log_of_all_branches_has_those_not_checked_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        assert!(log(path, Tips::Head, 0, 9).await.is_err());
        git(path, &["init", "-q", "-b", "main"]).await;
        for tips in [Tips::Head, Tips::All] {
            assert_eq!(log(path, tips, 0, 9).await.unwrap(), []);
        }

        commit_file(path, "a.txt", "a", "one").await;
        git(path, &["switch", "-q", "-c", "side"]).await;
        commit_file(path, "b.txt", "b", "on the side").await;
        git(path, &["switch", "-q", "main"]).await;
        let found = log(path, Tips::Head, 0, 9).await.unwrap();
        assert_eq!(subjects(&found), ["one"]);
        for tips in [Tips::All, Tips::Branch("side")] {
            let found = log(path, tips, 0, 9).await.unwrap();
            assert_eq!(subjects(&found), ["on the side", "one"]);
        }
    }

    #[tokio::test]
    async fn a_search_finds_messages_authors_and_ids() {
        let dir = repo().await;
        let path = dir.path();
        commit_file(path, "b.txt", "b", "Fix the [thing]\n\nBecause of Reasons").await;
        let all = log(path, Tips::Head, 0, 9).await.unwrap();
        let find = async |query: &str| search_log(path, Tips::Head, query, 9).await.unwrap();
        assert_eq!(subjects(&find("fix THE [thing]").await), [&all[0].subject]);
        assert_eq!(subjects(&find("reasons").await), [&all[0].subject]);
        assert_eq!(find("t@example").await.len(), 2);
        assert_eq!(find(&all[1].id[..8]).await, all[1..]);
        assert_eq!(find("--all").await, []);
        let one = search_log(path, Tips::Head, "t@example", 1).await.unwrap();
        assert_eq!(one.len(), 1);
    }

    #[tokio::test]
    async fn a_commit_lists_its_files() {
        let dir = repo().await;
        let path = dir.path();
        let long = "a line\n".repeat(20);
        std::fs::write(path.join("old ä.txt"), &long).unwrap();
        std::fs::write(path.join("c.bin"), [0, 1, 2]).unwrap();
        commit_file(path, "gone.txt", "1\n2\n", "two").await;
        std::fs::remove_file(path.join("gone.txt")).unwrap();
        std::fs::create_dir(path.join("sub")).unwrap();
        git(path, &["mv", "old ä.txt", "sub/new.txt"]).await;
        std::fs::write(path.join("sub/new.txt"), format!("{long}more\n")).unwrap();
        std::fs::write(path.join("c.bin"), [0, 1, 3]).unwrap();
        commit_file(path, "a.txt", "changed", "three\n\nBody\n").await;

        let log = log(path, Tips::Head, 0, 9).await.unwrap();
        let (message, found) = commit(path, &log[0].id).await.unwrap();
        assert_eq!(message, "three\n\nBody");
        let file = |path: &str, from: Option<&str>, status, lines| CommitFile {
            path: path.into(),
            from: from.map(str::to_owned),
            status,
            lines,
        };
        let expected = [
            file("a.txt", None, Status::Modified, Some((1, 1))),
            file("c.bin", None, Status::Modified, None),
            file("gone.txt", None, Status::Deleted, Some((0, 2))),
            file(
                "sub/new.txt",
                Some("old ä.txt"),
                Status::Modified,
                Some((1, 0)),
            ),
        ];
        assert_eq!(found, expected);
        // The first commit has no parent.
        let (_, first) = commit(path, &log[2].id).await.unwrap();
        assert_eq!(first, [file("a.txt", None, Status::New, Some((1, 0)))]);

        let id = &log[0].id;
        let texts = async |file: &str, from: Option<&str>| {
            (file_in_commit(path, id, file, from).await.unwrap())
                .map(|bytes| bytes.map(|bytes| String::from_utf8(bytes).unwrap()))
        };
        let [old, new] = texts("sub/new.txt", Some("old ä.txt")).await;
        assert_eq!(old.as_ref(), Some(&long));
        assert_eq!(new, Some(format!("{long}more\n")));
        assert_eq!(texts("gone.txt", None).await, [Some("1\n2\n".into()), None]);
        for id in ["HEAD", "--all", "abc", "main:a.txt"] {
            let error = commit(path, id).await.unwrap_err();
            assert!(matches!(error, GitError::CommitId(_)), "{id}");
        }
    }

    #[tokio::test]
    async fn a_merge_shows_what_it_brought_in() {
        let dir = repo().await;
        let path = dir.path();
        git(path, &["switch", "-q", "-c", "side"]).await;
        commit_file(path, "side.txt", "s", "side").await;
        git(path, &["switch", "-q", "main"]).await;
        commit_file(path, "main.txt", "m", "main").await;
        git(path, &["merge", "-q", "--no-edit", "side"]).await;
        let log = log(path, Tips::Head, 0, 1).await.unwrap();
        assert_eq!(log[0].parents.len(), 2);
        let (_, files) = commit(path, &log[0].id).await.unwrap();
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["side.txt"]);
    }

    #[tokio::test]
    async fn a_repository_says_how_far_it_is_from_its_remote() {
        let origin = repo().await;
        let dir = tempfile::tempdir().unwrap();
        let clone = dir.path().join("clone");
        let from = origin.path().to_string_lossy().into_owned();
        let to = clone.to_string_lossy().into_owned();
        git(dir.path(), &["clone", "-q", &from, &to]).await;
        commit_file(origin.path(), "theirs.txt", "t", "theirs").await;
        git(&clone, &["fetch", "-q"]).await;
        std::fs::create_dir(clone.join("sub")).unwrap();
        commit_file(&clone, "sub/x.txt", "x", "ours").await;
        commit_file(&clone, "sub/y.txt", "y", "ours too").await;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let found = repository(&clone.join("sub"), 3, now).await.unwrap();
        assert_eq!(found.head.branch.as_deref(), Some("main"));
        assert_eq!(found.prefix, "sub/");
        assert_eq!(found.url, None, "it's a folder");
        assert_eq!(found.upstream, Some((2, 1)));
        assert_eq!(found.last.unwrap().subject, "ours too");
        assert_eq!(found.weeks, [0, 0, 3]);
        let log = log(&clone, Tips::All, 0, 9).await.unwrap();
        let mut unpushed: Vec<&str> = (log.iter().filter(|commit| commit.unpushed))
            .map(|commit| commit.subject.as_str())
            .collect();
        unpushed.sort_unstable();
        assert_eq!(unpushed, ["ours", "ours too"]);

        let empty = tempfile::tempdir().unwrap();
        assert!(repository(empty.path(), 3, now).await.is_err());
        git(empty.path(), &["init", "-q", "-b", "main"]).await;
        let found = repository(empty.path(), 3, now).await.unwrap();
        assert_eq!((found.last, found.upstream), (None, None));
    }

    #[test]
    fn a_remotes_page_has_no_secrets() {
        let page = |url: &str| remote_url(&format!("origin\t{url} (fetch)\norigin\tx (push)"));
        for url in [
            "https://github.com/a/b.git",
            "https://github.com/a/b/",
            "https://me:token@github.com/a/b.git",
            "git@github.com:a/b.git",
            "ssh://git@github.com:22/a/b.git",
            "git://github.com/a/b",
        ] {
            assert_eq!(
                page(url).as_deref(),
                Some("https://github.com/a/b"),
                "{url}"
            );
        }
        for url in ["C:/a/b", r"C:\a\b", "/a/b", "../b", "file:///a/b", "./a:b"] {
            assert_eq!(page(url), None, "{url}");
        }
        let two = "fork\tgit@github.com:me/b (fetch)\norigin\tgit@github.com:a/b (fetch)";
        assert_eq!(remote_url(two).as_deref(), Some("https://github.com/a/b"));
        assert_eq!(remote_url(""), None);
    }
}
