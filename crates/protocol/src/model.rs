use std::{borrow::Cow, cmp::Reverse, fmt, ops::AddAssign, path::Path};

use serde::{Deserialize, Serialize};

use crate::ids::{ApprovalId, ItemId, ProjectId, SessionId, ThreadId, Timestamp, TurnId};

/// Not a `PathBuf`: the host may run a different OS than the client.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostPath(pub String);

impl HostPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `relative` has `/` between names; the result is written as the host writes it.
    pub fn join(&self, relative: &str) -> String {
        let root = self.as_str();
        let separator = if root.contains('\\') { "\\" } else { "/" };
        match relative {
            "" => root.to_owned(),
            relative => format!(
                "{}{separator}{}",
                root.trim_end_matches(['/', '\\']),
                relative.replace('/', separator)
            ),
        }
    }

    /// The path as a native one. Only meaningful on the host itself.
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

impl From<&Path> for HostPath {
    fn from(path: &Path) -> Self {
        Self(path.to_string_lossy().into_owned())
    }
}

impl fmt::Display for HostPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for HostPath {
    fn from(path: String) -> Self {
        Self(path)
    }
}

impl From<&str> for HostPath {
    fn from(path: &str) -> Self {
        Self(path.to_owned())
    }
}

// Added in 0.19. Where the file commands work: a project's folder, or with `thread_id` that
// thread's worktree (the project's folder when it has none). Paths in them are relative to it,
// with `/` between names; "" is the root itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct FileRoot {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

// Added in 0.19.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub directory: bool,
    // A dot name, or the Windows hidden attribute.
    pub hidden: bool,
}

// Added in 0.19.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileMatch {
    pub path: String,
    pub hidden: bool,
}

// Added in 0.26. Where a root's HEAD is: on a branch (with no commit before the first one), or
// detached at a commit.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitHead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    // Abbreviated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

// Added in 0.26.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitBranch {
    // With its remote, for a remote one: `origin/main`.
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
    // Its last commit.
    pub updated_at: Timestamp,
    // Checked out in another worktree, so this root can't switch to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
}

// Added in 0.50. A repository inside the root is one path: its folder's.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitChange {
    pub path: String,
    pub status: GitStatus,
}

// Added in 0.50. Against the last commit, staged or not. A renamed file is a deleted and a new one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitStatus {
    New,
    Modified,
    Deleted,
    #[serde(other)]
    Unknown,
}

// Added in 0.51. The repository a root is in.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitRepository {
    pub head: GitHead,
    // The root's path in it, ending in `/`, or empty at its top.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    // Its page on the web: `https://github.com/owner/name`. `None` if no remote is on a server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    // How far the branch is from the one it tracks, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<GitUpstream>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_commit: Option<GitCommit>,
    // Commits in each of the last weeks, this one last.
    pub weeks: Vec<u32>,
}

// Added in 0.51.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitUpstream {
    pub ahead: u32,
    pub behind: u32,
}

// Added in 0.51.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitCommit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub authored_at: Timestamp,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<GitRef>,
    // Its message's first line.
    pub subject: String,
    // The repository has remote branches, but none has this commit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpushed: bool,
}

// Added in 0.51. A branch or a tag that's at a commit.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitRef {
    // With its remote, for a remote one: `origin/main`.
    pub name: String,
    pub kind: GitRefKind,
}

// Added in 0.51.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitRefKind {
    Branch,
    Remote,
    Tag,
    #[serde(other)]
    Unknown,
}

// Added in 0.51. Paths are from the repository's top, which may be above the root.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitCommitFile {
    pub path: String,
    // Its path before, if the commit renamed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub status: GitStatus,
    // `None` if it isn't text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<GitLines>,
}

// Added in 0.51.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GitLines {
    pub added: u32,
    pub removed: u32,
}

// Added in 0.52. How much a turn changed in its thread's repository, whoever did it meanwhile.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TurnChanges {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
}

// Added in 0.51. Which commits to list: these and all before them.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GitTips {
    // Where the root is now.
    #[default]
    Head,
    // With its remote, for a remote one: `origin/main`.
    Branch {
        name: String,
    },
    // Every branch, the remotes' too.
    All,
    #[serde(other)]
    Unknown,
}

// Added in 0.53. What a root's files are compared with.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChangesScope {
    // The last commit.
    Uncommitted,
    // Where the branch started from the default one, uncommitted changes included.
    Branch,
    // Not as they are now: from the start of a thread's turn to the end of the same or a later one.
    // Both need a `TurnChanged`.
    Turns {
        thread_id: ThreadId,
        first: TurnId,
        last: TurnId,
    },
    #[serde(other)]
    Unknown,
}

pub const DEFAULT_THREAD_TITLE: &str = "New thread";

/// A string, not an enum, so a newer host can offer harnesses an older client doesn't know.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HarnessId(Cow<'static, str>);

impl HarnessId {
    pub const CLAUDE_CODE: Self = Self(Cow::Borrowed("claude_code"));
    pub const CODEX: Self = Self(Cow::Borrowed("codex"));
    pub const RAW_PTY: Self = Self(Cow::Borrowed("raw_pty"));

    pub fn new(id: impl Into<Cow<'static, str>>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HarnessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub name: String,
    pub available: bool,
    pub version: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    #[serde(default)]
    pub default_model: Option<String>,
    // Most careful first; the first is the default.
    #[serde(default)]
    pub access: Vec<Access>,
    /// Added in 0.11.
    #[serde(default)]
    pub status: HarnessStatus,
    // Added in 0.14. Whether it has skills to list (`ListSkills`) and take
    // (`ContentBlock::Skill`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skills: bool,
}

/// The CLI behind a harness, as the host last checked it (`RefreshHarnesses`).
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessStatus {
    pub checked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<HostPath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// `None` when the harness has no accounts, or it couldn't tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<HarnessAccount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<HarnessActivity>,
    /// What last went wrong checking, signing in or out, or updating.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    // Added in 0.34. `None` without a plan that has limits, or until the host has asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<HarnessUsage>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HarnessUsage {
    pub checked_at: Timestamp,
    pub limits: Vec<UsageLimit>,
}

// One of the plan's limits, which counts over a window and then starts anew.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct UsageLimit {
    // The harness's own, the same each time.
    pub id: String,
    // Per mille; `FULL` is used up.
    pub used: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,
    // The model it's for, when it isn't for all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Timestamp>,
    // `None` when there's too little to go by, or nothing left to use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forecast: Option<UsageForecast>,
}

// Where the limit is heading at the pace it's being used.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UsageForecast {
    // Until it resets, with this much used by then, per mille.
    Lasts {
        used: u32,
    },
    RunsOut {
        at: Timestamp,
    },
    #[serde(other)]
    Unknown,
}

impl UsageLimit {
    pub const FULL: u32 = 1000;

    pub fn is_full(&self) -> bool {
        self.used >= Self::FULL
    }

    // As it stands at `now`: one whose window has ended since it was checked is unused again.
    pub fn at(&self, now: Timestamp) -> Self {
        match self.resets_at {
            Some(resets_at) if resets_at <= now => Self {
                used: 0,
                resets_at: None,
                forecast: None,
                ..self.clone()
            },
            _ => self.clone(),
        }
    }
}

impl UsageLimit {
    // One that's used up, the last to reset, before the first to run out, before the fullest.
    fn urgency(&self) -> impl Ord + use<> {
        let resets_at = self.resets_at.filter(|_| self.is_full());
        let runs_out = match self.forecast {
            Some(UsageForecast::RunsOut { at }) => Some(Reverse(at)),
            _ => None,
        };
        (self.is_full(), resets_at, runs_out, self.used)
    }

    // The harness gives a scope only by name ("Fable"), which its models' labels and IDs have.
    fn counts(&self, model: Option<&ModelInfo>) -> bool {
        let Some(scope) = self.scope.as_ref().map(|scope| scope.to_lowercase()) else {
            return true;
        };
        model.is_some_and(|model| {
            [&model.label, &model.id]
                .into_iter()
                .any(|name| name.to_lowercase().contains(&scope))
        })
    }
}

impl HarnessUsage {
    // The most pressing limit at `now`. Those for a single model count only when there's no other.
    pub fn tightest(&self, now: Timestamp) -> Option<UsageLimit> {
        (self.limits.iter())
            .map(|limit| limit.at(now))
            .max_by_key(|limit| (limit.scope.is_none(), limit.urgency()))
    }

    // The most pressing of the `wanted` ones that using `model` counts towards.
    pub fn tightest_for(
        &self,
        model: Option<&ModelInfo>,
        now: Timestamp,
        wanted: impl Fn(&UsageLimit) -> bool,
    ) -> Option<UsageLimit> {
        (self.limits.iter())
            .filter(|limit| limit.counts(model))
            .map(|limit| limit.at(now))
            .filter(wanted)
            .max_by_key(UsageLimit::urgency)
    }
}

/// Labels as the user should read them ("Max 5×", not "max_5x").
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessAccount {
    pub signed_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessActivity {
    Checking,
    /// `url` is the sign-in page once the CLI has shown it; with `takes_code`, that page
    /// shows a code to send back with `SubmitSignInCode`.
    SigningIn {
        url: Option<String>,
        takes_code: bool,
    },
    SigningOut,
    Updating,
    #[serde(other)]
    Unknown,
}

impl HarnessInfo {
    /// The newer version the CLI can update to.
    pub fn update_available(&self) -> Option<&str> {
        let latest = self.status.latest_version.as_deref()?;
        let current = self.version.as_deref()?;
        (self.available && is_newer(latest, current)).then_some(latest)
    }
    pub fn model(&self, config: &RunConfig) -> Option<&ModelInfo> {
        let find = |id: Option<&String>| self.models.iter().find(|model| Some(&model.id) == id);
        find(config.model.as_ref())
            .or_else(|| find(self.default_model.as_ref()))
            .or(self.models.first())
    }

    pub fn fit(&self, config: &RunConfig) -> RunConfig {
        let access = match self.access.first() {
            Some(&default) => Some(
                (config.access)
                    .filter(|access| self.access.contains(access))
                    .unwrap_or(default),
            ),
            None => config.access,
        };
        let Some(model) = self.model(config) else {
            return RunConfig {
                access,
                ..config.clone()
            };
        };
        RunConfig {
            model: Some(model.id.clone()),
            effort: (config.effort)
                .filter(|effort| model.efforts.contains(effort))
                .or_else(|| model.default_effort()),
            fast_mode: config.fast_mode && model.fast_mode,
            access,
        }
    }
}

// Dotted numbers compared part by part; anything after a `-` or `+` is ignored.
fn is_newer(version: &str, than: &str) -> bool {
    let parts = |version: &str| -> Vec<u64> {
        let core = version.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next().unwrap_or_default();
        core.split('.')
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parts(version), parts(than));
    let len = a.len().max(b.len());
    let get = |parts: &[u64], i: usize| parts.get(i).copied().unwrap_or(0);
    for i in 0..len {
        match get(&a, i).cmp(&get(&b, i)) {
            std::cmp::Ordering::Equal => continue,
            order => return order.is_gt(),
        }
    }
    false
}

// Kune's levels; each harness maps the ones it offers onto its own modes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Supervised,
    AcceptEdits,
    Auto,
    FullAccess,
    #[serde(other)]
    Unknown,
}

impl Access {
    pub fn as_str(self) -> &'static str {
        match self {
            Access::Supervised => "supervised",
            Access::AcceptEdits => "accept_edits",
            Access::Auto => "auto",
            Access::FullAccess => "full_access",
            Access::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Self {
        [
            Access::Supervised,
            Access::AcceptEdits,
            Access::Auto,
            Access::FullAccess,
        ]
        .into_iter()
        .find(|access| access.as_str() == value)
        .unwrap_or(Access::Unknown)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Lowest first.
    #[serde(default)]
    pub efforts: Vec<Effort>,
    #[serde(default)]
    pub fast_mode: bool,
    // Added in 0.15. The harness's own default, when it has one per model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<Effort>,
}

impl ModelInfo {
    pub fn default_effort(&self) -> Option<Effort> {
        (self.default_effort)
            .filter(|effort| self.efforts.contains(effort))
            .or_else(|| {
                [Effort::High, Effort::Medium]
                    .into_iter()
                    .find(|effort| self.efforts.contains(effort))
            })
            .or(self.efforts.first().copied())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    XHigh,
    Max,
    #[serde(other)]
    Unknown,
}

impl Effort {
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
            Effort::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Self {
        [
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max,
        ]
        .into_iter()
        .find(|effort| effort.as_str() == value)
        .unwrap_or(Effort::Unknown)
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub fast_mode: bool,
    pub access: Option<Access>,
}

impl RunConfig {
    // Access changes apply to a live session; the rest need a new one.
    pub fn needs_restart(&self, other: &RunConfig) -> bool {
        self.model != other.model
            || self.effort != other.effort
            || self.fast_mode != other.fast_mode
    }
}

// Added in 0.22.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct NewSession {
    pub project_id: ProjectId,
    pub harness: HarnessId,
    #[serde(default)]
    pub config: RunConfig,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub root: HostPath,
    pub created_at: Timestamp,
    // Added in 0.38. Its icon was set with `SetProjectIcon`, not found in its folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_icon: bool,
    // Added in 0.39. The names of its saved secrets, sorted. The values never leave the host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

const MAX_SECRET_NAME: usize = 64;

// How a secret's name is kept: `Stripe API key` as `STRIPE_API_KEY`. `None` if nothing is left.
pub fn secret_name(text: &str) -> Option<String> {
    let words: Vec<&str> = (text.split(|c: char| !c.is_ascii_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect();
    let mut name = words.join("_").to_ascii_uppercase();
    name.truncate(MAX_SECRET_NAME);
    name.truncate(name.trim_end_matches('_').len());
    (!name.is_empty()).then_some(name)
}

// Added in 0.35. A folder worked in with some harness's CLI, as a project to add.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RecentFolder {
    pub path: HostPath,
    pub used_at: Timestamp,
    pub harnesses: Vec<HarnessId>,
}

/// An image file found in a project's folder (its favicon, logo or app icon), or a chosen one.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ProjectIcon {
    pub media_type: String,
    /// Base64.
    pub data: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project_id: ProjectId,
    pub title: String,
    pub harness: HarnessId,
    pub worktree: Option<Worktree>,
    pub status: ThreadStatus,
    pub archived: bool,
    // Added in 0.16. When it was pinned to the top of its project; `None` if it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<Timestamp>,
    // Added in 0.21. The thread whose agent started this one (Kune's `start_thread` tool).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ThreadId>,
    // Added in 0.33. The thread this one continues (`ForkThread`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    // Added in 0.32. Its agent got done since someone last looked, or the user marked it so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    // Added in 0.32. Doesn't notify.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    // Added in 0.32. Put away for a while; read it through `is_hidden`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Hidden>,
    /// Added in 0.4; older records and hosts leave it out.
    #[serde(default)]
    pub config: RunConfig,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Thread {
    pub fn is_hidden(&self, now: Timestamp) -> bool {
        match self.hidden {
            Some(Hidden::Until { at }) => now < at,
            Some(Hidden::UntilReply) => true,
            Some(Hidden::Unknown) | None => false,
        }
    }
}

// Added in 0.33. A thread continued from another knows it up to the end of `turn_id`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ForkedFrom {
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
}

// Added in 0.32. How long a thread stays hidden.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Hidden {
    Until {
        at: Timestamp,
    },
    // The host shows it again once the agent is done or asks something.
    UntilReply,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Worktree {
    pub path: HostPath,
    pub branch: String,
}

// Added in 0.29. How to make a thread's worktree.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct WorktreeOptions {
    // Goes before the branch's name as it is: `kune/`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    // Any text to name the branch after; the thread's title without one. The host makes a name of
    // it that nothing has yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub base: WorktreeBase,
    // Files git ignores to copy from the project's folder: `.env*`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
}

// Added in 0.29. What the new branch starts from.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeBase {
    // Where the project's folder is now.
    #[default]
    Current,
    // The repository's default branch.
    Default,
    // With its remote, for a remote one: `origin/main`.
    Branch {
        name: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    Idle,
    Running,
    AwaitingApproval,
    Errored,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub thread_id: ThreadId,
    pub harness: HarnessId,
    /// The harness's own session ID, e.g. what Claude Code takes for `--resume`.
    pub harness_session_id: Option<String>,
    // What the harness says it runs.
    pub model: Option<String>,
    // Added in 0.33. The `ModelInfo::id` it was started with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked_model: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub end_reason: Option<EndReason>,
}

impl Session {
    // As a `ModelInfo::id`, as far as that's known. The harness may add a variant in brackets.
    pub fn model_id(&self) -> Option<&str> {
        let reported = self.model.as_deref();
        (self.picked_model.as_deref())
            .or_else(|| reported.map(|model| model.split('[').next().unwrap_or(model)))
    }

    // Whether the model would find its own words, and its cache, in this session.
    pub fn is_with(&self, harness: &HarnessId, model: Option<&str>) -> bool {
        self.harness == *harness && same_model(self.model_id(), model)
    }
}

// An unknown one counts as the same.
pub fn same_model(a: Option<&str>, b: Option<&str>) -> bool {
    a.zip(b).is_none_or(|(a, b)| a == b)
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EndReason {
    Completed,
    Stopped,
    // Added in 0.37. Stopped at work, for Kune to restart into an update.
    Updated,
    Crashed {
        code: Option<i32>,
        message: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    /// `data` is base64.
    Image {
        media_type: String,
        data: String,
    },
    FileRef {
        path: HostPath,
        // Added in 0.47. The part that's meant, if it's not the whole file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines: Option<LineRange>,
    },
    /// Added in 0.7.
    Attachment(Attachment),
    // Added in 0.14. One of the harness's skills (`ListSkills`), for it to use.
    Skill {
        name: String,
    },
    // Added in 0.39. One of the project's secrets, for the agent to use.
    Secret {
        name: String,
        // The file with the value. The host sets it, whatever the client says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<HostPath>,
    },
    #[serde(other)]
    Unknown,
}

// Counts from 1, with both ends in it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

impl fmt::Display for LineRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.start == self.end {
            true => write!(f, "{}", self.start),
            false => write!(f, "{}-{}", self.start, self.end),
        }
    }
}

// As it's shown, and as most agents take it: `@src/a.rs:40-52`.
pub fn file_mention(path: &str, lines: Option<LineRange>) -> String {
    match lines {
        Some(lines) => format!("@{path}:{lines}"),
        None => format!("@{path}"),
    }
}

// Added in 0.14. Something the harness does on request, from its own files.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub scope: SkillScope,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillScope {
    User,
    Project,
    #[default]
    #[serde(other)]
    Unknown,
}

// A copy the host keeps (`UploadAttachment`); `path` is that copy, `name` the original's.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub kind: AttachmentKind,
    pub name: String,
    pub path: HostPath,
    pub media_type: String,
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    // The types models take as images.
    Image,
    File,
    #[serde(other)]
    Unknown,
}

impl AttachmentKind {
    pub const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

    pub fn of(media_type: &str) -> Self {
        if Self::IMAGE_TYPES.contains(&media_type) {
            AttachmentKind::Image
        } else {
            AttachmentKind::File
        }
    }
}

// Base64 in one frame (`MAX_FRAME`), with room to spare.
pub const MAX_ATTACHMENT: u64 = 10 * 1024 * 1024;

// Escaped as JSON it can more than double, and has to fit one frame.
pub const MAX_FILE_TEXT: u64 = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    pub session_id: SessionId,
    pub turn_id: Option<TurnId>,
    pub status: ItemStatus,
    pub created_at: Timestamp,
    /// Set by the host when the item completes; `None` while in progress, and for items an
    /// ended session cut short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<Timestamp>,
    pub kind: ItemKind,
}

impl Item {
    /// A new item with a fresh ID, created now.
    pub fn new(
        session_id: SessionId,
        turn_id: Option<TurnId>,
        status: ItemStatus,
        kind: ItemKind,
    ) -> Self {
        Self {
            id: ItemId::generate(),
            session_id,
            turn_id,
            status,
            created_at: Timestamp::now(),
            completed_at: None,
            kind,
        }
    }
}

// An agent a thread's agent started with a tool call, with a timeline of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Subagent {
    pub call: ItemId,
    pub session_id: SessionId,
    // Its items' turn, never one of the thread's. One sent more work starts another.
    pub turn_id: TurnId,
    pub status: ItemStatus,
    pub started_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<Timestamp>,
}

impl Subagent {
    pub fn new(call: ItemId, session_id: SessionId, turn_id: TurnId) -> Self {
        Self {
            call,
            session_id,
            turn_id,
            status: ItemStatus::InProgress,
            started_at: Timestamp::now(),
            completed_at: None,
        }
    }

    pub fn finished(self, status: ItemStatus) -> Self {
        Self {
            status,
            completed_at: Some(Timestamp::now()),
            ..self
        }
    }

    pub fn is_running(&self) -> bool {
        self.status == ItemStatus::InProgress
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    InProgress,
    Completed,
    Failed,
    Interrupted,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        content: Vec<ContentBlock>,
    },
    AssistantMessage {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall(ToolCall),
    Error {
        message: String,
    },
    // Added in 0.12. In progress while the harness summarizes the conversation to free its
    // context; completed again once the next model call measures what's left.
    Compaction(Compaction),
    // Added in 0.33. Comes before the message that tells an agent what it missed of the
    // conversation. Outside any turn.
    Handoff(Handoff),
    // Added in 0.41. Something the agent left running in the background came to its end, which
    // the item's status tells. Outside any turn if none was running.
    BackgroundEnded(BackgroundEnded),
    // Added in 0.43. The thread's goal was checked. Outside any turn if none was running.
    GoalChecked(GoalCheck),
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BackgroundEnded {
    // What the agent said it's for, else the command or the subagent's name.
    pub label: String,
    // `Shell` for a command, `Task` for a subagent.
    pub tool: ToolKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

// Added in 0.42. Something the agent left running, by the call that started it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub call: ItemId,
    pub session_id: SessionId,
    // The label and tool of the `BackgroundEnded` it ends with.
    pub label: String,
    pub tool: ToolKind,
    pub started_at: Timestamp,
}

// Added in 0.43. What the agent works towards, turn after turn, until a check finds it met.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Goal {
    pub condition: String,
    pub started_at: Timestamp,
    // How often it was found not to be met yet.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub checks: u32,
    // Why, the last time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct GoalCheck {
    pub verdict: GoalVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    // Of the whole goal, once it's over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalVerdict {
    // The agent goes on.
    NotMet,
    Met,
    // It can't be met, so the agent gave it up.
    Impossible,
    // It can't go on without the user. The goal stays.
    Blocked,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Handoff {
    pub reason: HandoffReason,
    // Who had the conversation before; the same as `to` when it stayed with it.
    pub from: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_model: Option<String>,
    pub to: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_model: Option<String>,
    // The harness copied its own conversation, so nothing had to be retold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native: bool,
    // Messages and tool calls that didn't fit. The agent can look them up.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffReason {
    // The thread went to another model, of the same harness or another.
    Switched,
    // The thread continues another (`Thread::forked_from`).
    Forked,
    // The harness no longer had its conversation.
    Lost,
    #[serde(other)]
    Unknown,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Compaction {
    pub trigger: Option<CompactionTrigger>,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionTrigger {
    Auto,
    // The user asked for it, e.g. with `/compact`.
    Manual,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    /// The harness's tool name, e.g. `Bash`.
    pub name: String,
    /// A one-line summary for the timeline, e.g. `cargo test`.
    pub title: String,
    pub tool: ToolKind,
    pub input: serde_json::Value,
    pub output: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Shell,
    Read,
    Edit,
    Write,
    Search,
    Fetch,
    Task,
    /// Added in 0.9. Asks the user questions (an approval with `questions`).
    Question,
    #[serde(other)]
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub id: ApprovalId,
    pub session_id: SessionId,
    pub item_id: Option<ItemId>,
    pub title: String,
    pub detail: Option<String>,
    pub requested_at: Timestamp,
    /// Added in 0.9. Set when the agent asks the user questions instead of for permission;
    /// the answers go back in `ResolveApproval`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    // Added in 0.24. Set when the agent asks for a key, token or password: `title` says which,
    // `detail` why. The value goes back in `ProvideSecret`, or a saved one's name in
    // `ProvideSavedSecret`; `ResolveApproval` can only decline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretRequest>,
    // Added in 0.40. Set when the agent itself asks before doing something: `title` is the
    // question, `detail` why. A yes is for this once, so there's no allowing it for the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRequest>,
    // Added in 0.54. Why the harness asks, when it says so, e.g. despite full access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    // Added in 0.54. The harness can't remember a yes, so there's no allowing it for the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
}

impl Approval {
    pub fn can_allow_for_session(&self) -> bool {
        !self.once && self.action.is_none() && self.questions.is_empty() && self.secret.is_none()
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ActionRequest {
    // What the button that allows it says, e.g. "Drop table".
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<ActionDetail>,
    // What can't be undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ActionDetail {
    pub label: String,
    pub value: String,
    // A command, path or ID, for a monospace font.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SecretRequest {
    // What the value looks like, e.g. `sk_test_…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

// A value the user typed for an agent. `Debug` leaves it out, so it can't end up in a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Question {
    pub question: String,
    /// A short label for it, e.g. "Auth method".
    #[serde(default)]
    pub header: Option<String>,
    /// Empty for a question the user answers in their own words.
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Allow,
    AllowForSession,
    Deny,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
}

impl AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
        self.cache_write_tokens += other.cache_write_tokens;
        self.cost_usd = match (self.cost_usd, other.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
}

// How full the conversation's context window is, as of the harness's last model call.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextUsage {
    pub used_tokens: u64,
    // `None` until the harness knows the model's window.
    pub window_tokens: Option<u64>,
    // Added in 0.31. When the provider drops its prompt cache of it, after which the next message
    // pays for all of it again; `None` if the harness doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_until: Option<Timestamp>,
}

impl ContextUsage {
    // Reading less than this again is cheap, so compacting it would mostly lose context.
    const WORTH_COMPACTING: u64 = 200_000;

    // When the cache of a context worth compacting goes.
    pub fn costly_after(&self) -> Option<Timestamp> {
        (self.cached_until).filter(|_| self.used_tokens >= Self::WORTH_COMPACTING)
    }

    // Of the window, 0 to 1; `None` without a window.
    pub fn fraction(&self) -> Option<f32> {
        let window = self.window_tokens.filter(|&window| window > 0)?;
        Some((self.used_tokens as f64 / window as f64).clamp(0., 1.) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_join_as_their_host_writes_them() {
        let join = |root: &str, relative| HostPath::from(root).join(relative);
        assert_eq!(
            join(r"C:\code\kune", "src/lib.rs"),
            r"C:\code\kune\src\lib.rs"
        );
        assert_eq!(
            join("/home/me/kune/", "src/lib.rs"),
            "/home/me/kune/src/lib.rs"
        );
        assert_eq!(join("/home/me", ""), "/home/me");
    }

    #[test]
    fn the_tightest_limit_is_the_one_in_the_way() {
        let limit = |id: &str, used, scope: Option<&str>, runs_out: Option<i64>| UsageLimit {
            id: id.into(),
            used,
            window_minutes: None,
            scope: scope.map(Into::into),
            resets_at: Some(Timestamp(100)),
            forecast: runs_out.map(|at| UsageForecast::RunsOut { at: Timestamp(at) }),
        };
        let tightest = |limits: &[UsageLimit], now| {
            let usage = HarnessUsage {
                checked_at: Timestamp(0),
                limits: limits.to_vec(),
            };
            usage.tightest(Timestamp(now)).map(|limit| limit.id)
        };
        let mut limits = vec![
            limit("model", 1000, Some("Fable"), None),
            limit("low", 100, None, None),
            limit("high", 800, None, None),
        ];
        assert_eq!(tightest(&[], 1), None);
        assert_eq!(tightest(&limits[..1], 1).as_deref(), Some("model"));
        assert_eq!(tightest(&limits, 1).as_deref(), Some("high"));
        limits.push(limit("later", 500, None, Some(90)));
        limits.push(limit("sooner", 300, None, Some(50)));
        assert_eq!(tightest(&limits, 1).as_deref(), Some("sooner"));
        limits.push(UsageLimit {
            resets_at: Some(Timestamp(10)),
            ..limit("full", 1000, None, None)
        });
        assert_eq!(tightest(&limits, 9).as_deref(), Some("full"));
        assert_eq!(tightest(&limits, 10).as_deref(), Some("sooner"));

        let usage = HarnessUsage {
            checked_at: Timestamp(0),
            limits,
        };
        let model = |id: &str, label: &str| ModelInfo {
            id: id.into(),
            label: label.into(),
            description: None,
            efforts: Vec::new(),
            fast_mode: false,
            default_effort: None,
        };
        let tightest = |model: Option<&ModelInfo>| {
            (usage.tightest_for(model, Timestamp(9), |_| true)).map(|limit| limit.id)
        };
        // Both used up: the model's resets last.
        let fable = model("claude-fable-5-2", "Fable 5.2");
        assert_eq!(tightest(Some(&fable)).as_deref(), Some("model"));
        let opus = model("claude-opus-5-5", "Opus 5.5");
        assert_eq!(tightest(Some(&opus)).as_deref(), Some("full"));
        assert_eq!(tightest(None).as_deref(), Some("full"));
    }

    #[test]
    fn context_fraction() {
        let context = |used_tokens, window_tokens| ContextUsage {
            used_tokens,
            window_tokens,
            cached_until: None,
        };
        assert_eq!(context(50, Some(200)).fraction(), Some(0.25));
        assert_eq!(context(500, Some(200)).fraction(), Some(1.));
        assert_eq!(context(50, Some(0)).fraction(), None);
        assert_eq!(context(50, None).fraction(), None);
    }

    #[test]
    fn usage_sums() {
        let mut total = Usage {
            input_tokens: 10,
            output_tokens: 5,
            ..Usage::default()
        };
        total += Usage {
            input_tokens: 1,
            cache_read_tokens: 100,
            cost_usd: Some(0.25),
            ..Usage::default()
        };
        total += Usage {
            cost_usd: Some(0.5),
            ..Usage::default()
        };
        assert_eq!(
            total,
            Usage {
                input_tokens: 11,
                output_tokens: 5,
                cache_read_tokens: 100,
                cache_write_tokens: 0,
                cost_usd: Some(0.75),
            }
        );
    }

    #[test]
    fn harness_ids_compare_by_value() {
        assert_eq!(HarnessId::new("codex".to_owned()), HarnessId::CODEX);
        let parsed: HarnessId = serde_json::from_str("\"claude_code\"").unwrap();
        assert_eq!(parsed, HarnessId::CLAUDE_CODE);
    }

    #[test]
    fn efforts_are_named_as_the_clis_spell_them() {
        use Effort::*;
        for effort in [Low, Medium, High, XHigh, Max] {
            assert_eq!(serde_json::to_value(effort).unwrap(), effort.as_str());
        }
        let parsed: Effort = serde_json::from_str("\"minimal\"").unwrap();
        assert_eq!(parsed, Unknown);
    }

    #[test]
    fn configs_fit_the_harness() {
        let model = |id: &str, efforts: &[Effort], fast_mode| ModelInfo {
            id: id.into(),
            label: id.into(),
            description: None,
            efforts: efforts.to_vec(),
            fast_mode,
            default_effort: None,
        };
        let info = HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: "Claude Code".into(),
            available: true,
            version: None,
            models: vec![
                model("small", &[], false),
                model("big", &[Effort::Low, Effort::High], true),
                model("mid", &[Effort::Low, Effort::Medium], false),
            ],
            default_model: Some("big".into()),
            access: vec![],
            skills: false,
            status: HarnessStatus::default(),
        };
        let fit = |model: Option<&str>, effort, fast_mode| {
            info.fit(&RunConfig {
                model: model.map(Into::into),
                effort,
                fast_mode,
                access: None,
            })
        };
        let config = |model: &str, effort, fast_mode| RunConfig {
            model: Some(model.into()),
            effort,
            fast_mode,
            access: None,
        };

        assert_eq!(
            fit(None, None, false),
            config("big", Some(Effort::High), false)
        );
        assert_eq!(
            fit(Some("gone"), Some(Effort::Low), true),
            config("big", Some(Effort::Low), true)
        );
        assert_eq!(
            fit(Some("mid"), Some(Effort::Max), true),
            config("mid", Some(Effort::Medium), false)
        );
        assert_eq!(
            fit(Some("small"), Some(Effort::High), false),
            config("small", None, false)
        );

        let own_default = |default_effort| HarnessInfo {
            models: vec![ModelInfo {
                default_effort,
                ..model("big", &[Effort::Low, Effort::High], false)
            }],
            ..info.clone()
        };
        let effort = |info: HarnessInfo| info.fit(&RunConfig::default()).effort;
        assert_eq!(effort(own_default(Some(Effort::Low))), Some(Effort::Low));
        assert_eq!(effort(own_default(Some(Effort::Max))), Some(Effort::High));

        let bare = HarnessInfo {
            models: vec![],
            default_model: None,
            ..info.clone()
        };
        let config = RunConfig {
            model: Some("x".into()),
            effort: Some(Effort::Max),
            fast_mode: true,
            access: Some(Access::FullAccess),
        };
        assert_eq!(bare.fit(&config), config);
    }

    #[test]
    fn updates_need_a_newer_version() {
        assert!(is_newer("2.1.347", "2.1.345"));
        assert!(is_newer("2.2.0", "2.1.999"));
        assert!(is_newer("v1.10", "1.9.9"));
        assert!(!is_newer("2.1.345", "2.1.345"));
        assert!(!is_newer("2.1.345", "2.1.347"));
        assert!(!is_newer("2.1.345-beta", "2.1.345"));
        assert!(!is_newer("2.1", "2.1.0"));

        let mut info = HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: "Claude Code".into(),
            available: true,
            version: Some("2.1.345".into()),
            models: vec![],
            default_model: None,
            access: vec![],
            skills: false,
            status: HarnessStatus {
                latest_version: Some("2.1.347".into()),
                ..HarnessStatus::default()
            },
        };
        assert_eq!(info.update_available(), Some("2.1.347"));
        info.version = Some("2.1.347".into());
        assert_eq!(info.update_available(), None);
        info.version = None;
        assert_eq!(info.update_available(), None);
    }

    #[test]
    fn access_fits_the_harness() {
        let info = HarnessInfo {
            id: HarnessId::CLAUDE_CODE,
            name: "Claude Code".into(),
            available: true,
            version: None,
            models: vec![],
            default_model: None,
            access: vec![Access::Supervised, Access::FullAccess],
            skills: false,
            status: HarnessStatus::default(),
        };
        let fit = |access| {
            info.fit(&RunConfig {
                access,
                ..RunConfig::default()
            })
        };
        assert_eq!(fit(None).access, Some(Access::Supervised));
        assert_eq!(
            fit(Some(Access::FullAccess)).access,
            Some(Access::FullAccess)
        );
        assert_eq!(fit(Some(Access::Auto)).access, Some(Access::Supervised));
        assert_eq!(fit(Some(Access::Unknown)).access, Some(Access::Supervised));

        let parsed: Access = serde_json::from_str("\"read_only\"").unwrap();
        assert_eq!(parsed, Access::Unknown);
        assert_eq!(Access::parse("read_only"), Access::Unknown);
        for access in [
            Access::Supervised,
            Access::AcceptEdits,
            Access::Auto,
            Access::FullAccess,
        ] {
            assert_eq!(serde_json::to_value(access).unwrap(), access.as_str());
            assert_eq!(Access::parse(access.as_str()), access);
        }
        assert_eq!(
            serde_json::to_value(Access::AcceptEdits).unwrap(),
            "accept_edits"
        );
    }

    #[test]
    fn only_access_changes_skip_a_restart() {
        let config = RunConfig {
            model: Some("a".into()),
            ..RunConfig::default()
        };
        let access = RunConfig {
            access: Some(Access::FullAccess),
            ..config.clone()
        };
        assert!(!config.needs_restart(&access));
        let model = RunConfig {
            model: Some("b".into()),
            ..config.clone()
        };
        assert!(config.needs_restart(&model));
    }
}
