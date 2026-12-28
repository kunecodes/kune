use serde::{Deserialize, Serialize};

use crate::{
    ids::{ApprovalId, ItemId, ProjectId, TerminalId, ThreadId, TurnId},
    model::{
        ApprovalDecision, Attachment, ChangesScope, ContentBlock, DirEntry, FileMatch, FileRoot,
        ForkedFrom, GitBranch, GitChange, GitCommit, GitCommitFile, GitHead, GitRepository,
        GitTips, HarnessId, HarnessInfo, Hidden, HostPath, NewSession, Project, ProjectIcon,
        RecentFolder, RunConfig, Secret, Skill, Thread, WorktreeOptions,
    },
    terminal::TerminalSize,
};

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    CreateProject {
        root: HostPath,
        name: Option<String>,
    },
    // Deletes its threads too.
    RemoveProject {
        project_id: ProjectId,
    },
    // Added in 0.30. Removes it but keeps its threads, which come back with `CreateProject` in
    // the same folder. Not a flag on `RemoveProject`: an older host would ignore it and delete.
    HideProject {
        project_id: ProjectId,
    },
    // Added in 0.38. An empty name goes back to the folder's.
    RenameProject {
        project_id: ProjectId,
        name: String,
    },
    // Added in 0.38. A small PNG; `None` goes back to the one found in the folder.
    SetProjectIcon {
        project_id: ProjectId,
        icon: Option<ProjectIcon>,
    },
    /// Added in 0.6.
    GetProjectIcon {
        project_id: ProjectId,
    },
    // Added in 0.39. `name` goes through `secret_name`. Nothing gives the value back: the host
    // keeps it in a private file, whose path agents get from a `ContentBlock::Secret`.
    SaveSecret {
        project_id: ProjectId,
        name: String,
        secret: Secret,
        // Without it a name that's taken is refused (`InvalidState`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace: bool,
    },
    // Added in 0.39.
    RemoveSecret {
        project_id: ProjectId,
        name: String,
    },
    CreateThread {
        project_id: ProjectId,
        harness: HarnessId,
        title: Option<String>,
        /// Run in a new git worktree instead of the project folder. Added in 0.2; older
        /// clients omit it and get `false`.
        #[serde(default)]
        worktree: bool,
        /// Added in 0.4.
        #[serde(default)]
        config: RunConfig,
        // Added in 0.17. Chosen by the client, so a retry can't create a second thread.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<ThreadId>,
        // Added in 0.29. With `worktree`; without them the host uses its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_options: Option<WorktreeOptions>,
    },
    /// Takes effect from the next message; a running session restarts for it then.
    SetThreadConfig {
        thread_id: ThreadId,
        config: RunConfig,
    },
    // Added in 0.33. Takes effect from the next message, which tells the other harness what it
    // missed. Not a field on `SetThreadConfig`: an older host would ignore it.
    SetThreadHarness {
        thread_id: ThreadId,
        harness: HarnessId,
        #[serde(default)]
        config: RunConfig,
    },
    // Added in 0.33. A new thread that continues another from the end of one of its turns, in the
    // same project. It shares the other's checkout, or gets a worktree that starts from there.
    ForkThread {
        // Chosen by the client, so a retry can't create a second one.
        thread_id: ThreadId,
        from: ForkedFrom,
        harness: HarnessId,
        title: Option<String>,
        #[serde(default)]
        config: RunConfig,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        worktree: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_options: Option<WorktreeOptions>,
    },
    RenameThread {
        thread_id: ThreadId,
        title: String,
    },
    ArchiveThread {
        thread_id: ThreadId,
        archived: bool,
        // Added in 0.29. Archiving: delete the thread's worktree too, unless it has uncommitted
        // changes. Its branch stays, and so it comes back when the thread is used again.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove_worktree: bool,
    },
    // Added in 0.16.
    PinThread {
        thread_id: ThreadId,
        pinned: bool,
    },
    // Added in 0.32.
    MarkThread {
        thread_id: ThreadId,
        unread: bool,
    },
    // Added in 0.32.
    MuteThread {
        thread_id: ThreadId,
        muted: bool,
    },
    // Added in 0.32. `None` shows it again.
    HideThread {
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hidden: Option<Hidden>,
    },
    // Added in 0.22. A message is being written: the host may start the agent now, so it's up
    // by the time the message comes. Safe to repeat, and to never follow up on.
    PrepareSession {
        thread_id: ThreadId,
        // For a thread that doesn't exist yet: what its `CreateThread` will say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new: Option<NewSession>,
        // Added in 0.23. As in the `SendMessage` to come.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        suggest: bool,
    },
    SendMessage {
        thread_id: ThreadId,
        content: Vec<ContentBlock>,
        // Added in 0.17. The user message item's ID, so a retry can't send it twice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<ItemId>,
        // Added in 0.20. While a turn runs, the message goes into it (the agent reads it after
        // its next tool call) instead of being refused; with no turn it's an ordinary message.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steer: bool,
        // Added in 0.23. Suggest the user's next message once the turn is done
        // (`PromptSuggested`), if the harness can.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        suggest: bool,
    },
    Interrupt {
        thread_id: ThreadId,
        // Added in 0.28. If the agent hasn't answered by the time it stops, the turn is
        // withdrawn (`TurnWithdrawn`), its message with it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        take_back: bool,
    },
    // Added in 0.55. Takes back a steered message the agent hasn't read yet. One it has read, or
    // that its harness can't take back, still shows up in the thread. Safe to repeat.
    WithdrawMessage {
        thread_id: ThreadId,
        message_id: ItemId,
    },
    StopThread {
        thread_id: ThreadId,
    },
    // Added in 0.42. Ends one of the thread's background tasks and nothing else. Safe to repeat.
    StopBackground {
        thread_id: ThreadId,
        call: ItemId,
    },
    // Added in 0.43. Gives up the thread's goal, and stops the turn working on it. Safe to repeat.
    ClearGoal {
        thread_id: ThreadId,
    },
    ResolveApproval {
        thread_id: ThreadId,
        approval_id: ApprovalId,
        decision: ApprovalDecision,
        /// Added in 0.9. For an approval with questions, one per question: the picked
        /// options' labels, or the user's own words.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<Vec<String>>,
    },
    // Added in 0.24. The value an approval with `secret` asks for. Apart from `ResolveApproval`
    // so it can't reach a harness: the host only writes it to a private file.
    ProvideSecret {
        thread_id: ThreadId,
        approval_id: ApprovalId,
        secret: Secret,
    },
    // Added in 0.39. Answers such an approval with one of the project's saved secrets.
    ProvideSavedSecret {
        thread_id: ThreadId,
        approval_id: ApprovalId,
        name: String,
    },
    ListHarnesses,
    /// Added in 0.7. Stores the file on the host for a later `SendMessage`; `data` is base64.
    UploadAttachment {
        name: String,
        data: String,
    },
    /// Added in 0.7. Only attachments the host stored.
    GetAttachment {
        path: HostPath,
    },
    /// Added in 0.8. A one-off answer from the harness, outside any thread: short text like a
    /// thread's title. `model: None` is the harness's default.
    GenerateText {
        harness: HarnessId,
        model: Option<String>,
        prompt: String,
    },
    /// Added in 0.11. Checks the CLI (where it is, its version and the latest one, who's
    /// signed in); `None` checks every harness. Replies once done; the results come as
    /// `HarnessUpdated`.
    RefreshHarnesses {
        harness: Option<HarnessId>,
    },
    /// Added in 0.11. Starts the CLI's own sign-in and replies at once; the activity
    /// (`SigningIn`, with the page once shown) and the result come as `HarnessUpdated`.
    SignIn {
        harness: HarnessId,
    },
    /// Added in 0.11. The code the sign-in page shows, for a sign-in that `takes_code`.
    SubmitSignInCode {
        harness: HarnessId,
        code: String,
    },
    /// Added in 0.11.
    CancelSignIn {
        harness: HarnessId,
    },
    /// Added in 0.11. Replies once signed out.
    SignOut {
        harness: HarnessId,
    },
    /// Added in 0.11. Updates the CLI to its latest version; replies at once, and the
    /// result comes as `HarnessUpdated`.
    UpdateHarness {
        harness: HarnessId,
    },
    // Added in 0.14. The harness's skills for a project: the user's and the project's.
    ListSkills {
        harness: HarnessId,
        project_id: ProjectId,
    },
    // Added in 0.18. The folders in `path` on the host (its home without one), for picking a
    // project's folder from another device. Hidden ones are left out.
    BrowseFolders {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<HostPath>,
    },
    // Added in 0.35. Folders the harnesses' CLIs were used in outside Kune and that aren't projects
    // yet, the last used first.
    ListRecentFolders,
    // Added in 0.19, like the file commands after it. A folder's entries, `.git` left out,
    // folders first, then by name ignoring case.
    ListDirectory {
        root: FileRoot,
        path: String,
    },
    // Added in 0.45. A file inside the root, as text.
    ReadFile {
        root: FileRoot,
        path: String,
    },
    // Added in 0.49. Writes the file's text, in the encoding it has, but only over `version`, which
    // `File` or `Written` came with. Without one it's a new file, and its folders are made too.
    WriteFile {
        root: FileRoot,
        path: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    // Added in 0.48. The same file as git has it in the last commit.
    ReadCommitted {
        root: FileRoot,
        path: String,
    },
    // Added in 0.50. The root's files that differ from the last commit.
    ListChanges {
        root: FileRoot,
    },
    // Added in 0.51.
    GetRepository {
        root: FileRoot,
    },
    // Added in 0.51. Children before their parents, up to 1,000. With `query`, the ones whose
    // message, author or ID has it, the latest first, up to 200 and without `skip`.
    ListCommits {
        root: FileRoot,
        tips: GitTips,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default)]
        skip: u32,
        limit: u32,
    },
    // Added in 0.51.
    GetCommit {
        root: FileRoot,
        id: String,
    },
    // Added in 0.51. A file as a `GitCommitFile` has it, before and after the commit.
    ReadCommitFile {
        root: FileRoot,
        id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    // Added in 0.52. The files a turn with a `TurnChanged` changed.
    GetTurnChanges {
        thread_id: ThreadId,
        turn_id: TurnId,
    },
    // Added in 0.52. One of those, before and after the turn: a `Reply::CommitFile`.
    ReadTurnFile {
        thread_id: ThreadId,
        turn_id: TurnId,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    // Added in 0.53. The files that differ from what `scope` says.
    GetChangedFiles {
        root: FileRoot,
        scope: ChangesScope,
    },
    // Added in 0.53. One of those, before and after: a `Reply::CommitFile`.
    ReadChangedFile {
        root: FileRoot,
        scope: ChangesScope,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    // Files whose relative path has every word of `query`, best first, up to 500.
    SearchFiles {
        root: FileRoot,
        query: String,
        show_hidden: bool,
    },
    // Added in 0.46. The files that paths in a text mean: from the root, or if there's none, the
    // only one whose path ends in it.
    FindFiles {
        root: FileRoot,
        paths: Vec<String>,
    },
    // `path` may name folders that don't exist yet; they're made too. Never overwrites.
    CreateEntry {
        root: FileRoot,
        path: String,
        directory: bool,
    },
    // Renames in place; `name` is a name, not a path. Never overwrites.
    RenameEntry {
        root: FileRoot,
        path: String,
        name: String,
    },
    // Moves it to the host's trash.
    TrashEntry {
        root: FileRoot,
        path: String,
    },
    // Added in 0.25. An image file inside the root, as an agent's markdown links to it: `link` is
    // a path, relative or absolute, or a `file://` URL.
    GetImage {
        root: FileRoot,
        link: String,
    },
    // Added in 0.26, like the two after it. The root's local branches, then the remotes' without
    // a local one by their name; the latest commit first in both.
    ListBranches {
        root: FileRoot,
    },
    // A `remote` one gets a local branch that tracks it. Refused (`InvalidState`) while an agent
    // works in the folder, and by git when uncommitted changes would be overwritten.
    SwitchBranch {
        root: FileRoot,
        name: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remote: bool,
    },
    // From where the root is now, and switches to it; refused like `SwitchBranch`.
    CreateBranch {
        root: FileRoot,
        name: String,
    },
    // Added in 0.29. Names the branch of a thread's worktree after `name`, as `WorktreeOptions`
    // do. Leaves it alone once it's pushed, or the thread has switched to another.
    RenameWorktreeBranch {
        thread_id: ThreadId,
        prefix: String,
        name: String,
    },
    // Added in 0.36. Starts a shell in the root, or in the home folder without one. The client
    // picks the ID, so a retry can't start two. Its output comes from `Stream::Terminal`.
    OpenTerminal {
        terminal_id: TerminalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root: Option<FileRoot>,
        // Added in 0.58. Where to start instead, if it's still there: a `TerminalFolder`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<HostPath>,
        size: TerminalSize,
    },
    // Ends the shell and what runs in it, and forgets its output.
    CloseTerminal {
        terminal_id: TerminalId,
    },
    /// A command from a newer client. The host answers `ErrorCode::Unsupported`.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Project {
        project: Project,
    },
    Thread {
        thread: Thread,
    },
    Harnesses {
        harnesses: Vec<HarnessInfo>,
    },
    ProjectIcon {
        icon: Option<ProjectIcon>,
    },
    Attachment {
        attachment: Attachment,
    },
    AttachmentData {
        media_type: String,
        /// Base64.
        data: String,
    },
    Image {
        media_type: String,
        // Base64.
        data: String,
        // Its own size, in pixels.
        width: u32,
        height: u32,
    },
    Text {
        text: String,
    },
    Skills {
        skills: Vec<Skill>,
    },
    Folders {
        path: HostPath,
        // `None` at the top of the file system.
        parent: Option<HostPath>,
        // Names, sorted case-insensitively.
        folders: Vec<String>,
        // Where the file system starts: its drives on Windows, `/` elsewhere.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        roots: Vec<HostPath>,
    },
    RecentFolders {
        folders: Vec<RecentFolder>,
    },
    Entries {
        entries: Vec<DirEntry>,
    },
    File {
        // In bytes, on the host's disk.
        size: u64,
        // `None` if it isn't text or is larger than `MAX_FILE_TEXT`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        // Added in 0.49. What's on the disk now, to write over it. `None` if that can't be done:
        // it's write-protected, or not all of it is valid text, which writing would lose.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    // Added in 0.49. The version there is now, or `None` if nothing was written: it's another
    // file by now than the one the client had.
    Written {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    // `None` if there's nothing to compare the file with: it isn't in the last commit or not in
    // git at all, or what's there isn't text or too large.
    Committed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    // Added in 0.50. Empty outside a git repository too. Only the first 10,000.
    Changes {
        changes: Vec<GitChange>,
    },
    // Added in 0.51. `None` when the root isn't in a git repository.
    Repository {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<Box<GitRepository>>,
    },
    // Added in 0.51.
    Commits {
        commits: Vec<GitCommit>,
        // There are more than these.
        more: bool,
    },
    // Added in 0.51. A merge's files are what it changed on the branch it was made on.
    Commit {
        message: String,
        // Only the first 2,000.
        files: Vec<GitCommitFile>,
        more: bool,
    },
    // Added in 0.52.
    TurnChanges {
        // The project's folder in the repository, as `GitRepository` has it.
        prefix: String,
        // Only the first 2,000.
        files: Vec<GitCommitFile>,
        more: bool,
    },
    // Added in 0.53.
    ChangedFiles {
        // The project's folder in the repository, as `GitRepository` has it.
        prefix: String,
        // Only the first 2,000.
        files: Vec<GitCommitFile>,
        more: bool,
        // The branch they're compared with, for `ChangesScope::Branch`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    // Added in 0.51. `None` where there's no such file, or what's there isn't text or too large.
    CommitFile {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new: Option<String>,
    },
    // One per path asked for, as it's written on disk. `None` if there's no such file, or several.
    FilesFound {
        paths: Vec<Option<String>>,
    },
    FileMatches {
        matches: Vec<FileMatch>,
        // There were more than these.
        truncated: bool,
        // Some folders couldn't be read.
        incomplete: bool,
    },
    Branches {
        // `None` when the root isn't in a git repository.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<GitHead>,
        branches: Vec<GitBranch>,
        // Added in 0.29. What `WorktreeBase::Default` starts from: one of `branches`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    #[serde(other)]
    Unknown,
}
