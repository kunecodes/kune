use protocol::{Command, DeviceId};

use crate::HostError;

// Who's on the other end of a connection. Set by whoever makes it (`Host::connect_as`), never
// taken from the client's `Hello`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caller {
    // This device's own app.
    Local,
    // Another of the account's devices, as the relay channel authenticated it.
    Remote { device_id: DeviceId },
}

// A paired device is the owner, remotely: it may do what the local app does, except what
// only works sitting at this machine. Every command is listed, so a new one has to be decided.
pub(crate) fn check(caller: Caller, command: &Command) -> Result<(), HostError> {
    if caller == Caller::Local {
        return Ok(());
    }
    match command {
        // Sign-in finishes in a browser on this machine (the OAuth redirect comes back to its
        // loopback), which someone at another device can't see.
        Command::SignIn { .. }
        | Command::SubmitSignInCode { .. }
        | Command::CancelSignIn { .. } => Err(HostError::Forbidden(
            "sign in on the host's own machine".into(),
        )),
        Command::CreateProject { .. }
        | Command::RemoveProject { .. }
        | Command::HideProject { .. }
        | Command::RenameProject { .. }
        | Command::SetProjectIcon { .. }
        | Command::GetProjectIcon { .. }
        | Command::SaveSecret { .. }
        | Command::RemoveSecret { .. }
        | Command::CreateThread { .. }
        | Command::SetThreadConfig { .. }
        | Command::SetThreadHarness { .. }
        | Command::ForkThread { .. }
        | Command::RenameThread { .. }
        | Command::ArchiveThread { .. }
        | Command::PinThread { .. }
        | Command::MarkThread { .. }
        | Command::MuteThread { .. }
        | Command::HideThread { .. }
        | Command::PrepareSession { .. }
        | Command::SendMessage { .. }
        | Command::Interrupt { .. }
        | Command::WithdrawMessage { .. }
        | Command::StopThread { .. }
        | Command::StopBackground { .. }
        | Command::ClearGoal { .. }
        | Command::ResolveApproval { .. }
        | Command::ProvideSecret { .. }
        | Command::ProvideSavedSecret { .. }
        | Command::ListHarnesses
        | Command::UploadAttachment { .. }
        | Command::GetAttachment { .. }
        | Command::GenerateText { .. }
        | Command::RefreshHarnesses { .. }
        | Command::SignOut { .. }
        | Command::UpdateHarness { .. }
        | Command::ListSkills { .. }
        | Command::BrowseFolders { .. }
        | Command::ListRecentFolders
        | Command::ListDirectory { .. }
        | Command::ReadFile { .. }
        | Command::ReadCommitted { .. }
        | Command::ListChanges { .. }
        | Command::GetRepository { .. }
        | Command::ListCommits { .. }
        | Command::GetCommit { .. }
        | Command::ReadCommitFile { .. }
        | Command::GetTurnChanges { .. }
        | Command::ReadTurnFile { .. }
        | Command::GetChangedFiles { .. }
        | Command::ReadChangedFile { .. }
        | Command::WriteFile { .. }
        | Command::SearchFiles { .. }
        | Command::FindFiles { .. }
        | Command::CreateEntry { .. }
        | Command::RenameEntry { .. }
        | Command::TrashEntry { .. }
        | Command::GetImage { .. }
        | Command::ListBranches { .. }
        | Command::SwitchBranch { .. }
        | Command::CreateBranch { .. }
        | Command::RenameWorktreeBranch { .. }
        | Command::OpenTerminal { .. }
        | Command::CloseTerminal { .. }
        | Command::Unknown => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use protocol::{
        ApprovalDecision, ApprovalId, ChangesScope, ErrorCode, FileRoot, ForkedFrom, GitTips,
        HarnessId, HostPath, ItemId, ProjectId, RunConfig, Secret, TerminalId, TerminalSize,
        ThreadId, TurnId,
    };

    use super::*;

    fn remote() -> Caller {
        Caller::Remote {
            device_id: DeviceId::generate(),
        }
    }

    fn every_command() -> Vec<Command> {
        let harness = HarnessId::CLAUDE_CODE;
        let root = FileRoot {
            project_id: ProjectId::generate(),
            thread_id: None,
        };
        let project_id = ProjectId::generate();
        let thread_id = ThreadId::generate();
        vec![
            Command::CreateProject {
                root: HostPath::from("/tmp/p"),
                name: None,
            },
            Command::RemoveProject { project_id },
            Command::HideProject { project_id },
            Command::RenameProject {
                project_id,
                name: "p".into(),
            },
            Command::SetProjectIcon {
                project_id,
                icon: None,
            },
            Command::GetProjectIcon { project_id },
            Command::SaveSecret {
                project_id,
                name: "TOKEN".into(),
                secret: Secret("s".into()),
                replace: false,
            },
            Command::RemoveSecret {
                project_id,
                name: "TOKEN".into(),
            },
            Command::CreateThread {
                project_id,
                harness: harness.clone(),
                title: None,
                worktree: false,
                config: RunConfig::default(),
                thread_id: None,
                worktree_options: None,
            },
            Command::SetThreadConfig {
                thread_id,
                config: RunConfig::default(),
            },
            Command::SetThreadHarness {
                thread_id,
                harness: harness.clone(),
                config: RunConfig::default(),
            },
            Command::ForkThread {
                thread_id,
                from: ForkedFrom {
                    thread_id,
                    turn_id: TurnId::generate(),
                },
                harness: harness.clone(),
                title: None,
                config: RunConfig::default(),
                worktree: false,
                worktree_options: None,
            },
            Command::RenameThread {
                thread_id,
                title: "t".into(),
            },
            Command::ArchiveThread {
                thread_id,
                archived: true,
                remove_worktree: false,
            },
            Command::PinThread {
                thread_id,
                pinned: true,
            },
            Command::MarkThread {
                thread_id,
                unread: true,
            },
            Command::MuteThread {
                thread_id,
                muted: true,
            },
            Command::HideThread {
                thread_id,
                hidden: None,
            },
            Command::PrepareSession {
                thread_id,
                new: None,
                suggest: false,
            },
            Command::SendMessage {
                thread_id,
                content: Vec::new(),
                message_id: Some(ItemId::generate()),
                steer: false,
                suggest: false,
            },
            Command::Interrupt {
                thread_id,
                take_back: false,
            },
            Command::WithdrawMessage {
                thread_id,
                message_id: ItemId::generate(),
            },
            Command::StopThread { thread_id },
            Command::StopBackground {
                thread_id,
                call: ItemId::generate(),
            },
            Command::ClearGoal { thread_id },
            Command::ResolveApproval {
                thread_id,
                approval_id: ApprovalId::generate(),
                decision: ApprovalDecision::Allow,
                answers: Vec::new(),
            },
            Command::ProvideSecret {
                thread_id,
                approval_id: ApprovalId::generate(),
                secret: Secret("s".into()),
            },
            Command::ProvideSavedSecret {
                thread_id,
                approval_id: ApprovalId::generate(),
                name: "TOKEN".into(),
            },
            Command::ListHarnesses,
            Command::UploadAttachment {
                name: "a.txt".into(),
                data: String::new(),
            },
            Command::GetAttachment {
                path: HostPath::from("/tmp/a.txt"),
            },
            Command::GenerateText {
                harness: harness.clone(),
                model: None,
                prompt: "p".into(),
            },
            Command::RefreshHarnesses { harness: None },
            Command::SignIn {
                harness: harness.clone(),
            },
            Command::SubmitSignInCode {
                harness: harness.clone(),
                code: "c".into(),
            },
            Command::CancelSignIn {
                harness: harness.clone(),
            },
            Command::SignOut {
                harness: harness.clone(),
            },
            Command::UpdateHarness {
                harness: harness.clone(),
            },
            Command::ListSkills {
                harness,
                project_id,
            },
            Command::BrowseFolders { path: None },
            Command::ListRecentFolders,
            Command::ListDirectory {
                root,
                path: String::new(),
            },
            Command::ReadFile {
                root,
                path: "lib.rs".into(),
            },
            Command::ReadCommitted {
                root,
                path: "lib.rs".into(),
            },
            Command::ListChanges { root },
            Command::GetRepository { root },
            Command::ListCommits {
                root,
                tips: GitTips::All,
                query: None,
                skip: 0,
                limit: 10,
            },
            Command::GetCommit {
                root,
                id: "1be0242".into(),
            },
            Command::ReadCommitFile {
                root,
                id: "1be0242".into(),
                path: "lib.rs".into(),
                from: None,
            },
            Command::GetTurnChanges {
                thread_id,
                turn_id: TurnId::generate(),
            },
            Command::ReadTurnFile {
                thread_id,
                turn_id: TurnId::generate(),
                path: "lib.rs".into(),
                from: None,
            },
            Command::GetChangedFiles {
                root,
                scope: ChangesScope::Branch,
            },
            Command::ReadChangedFile {
                root,
                scope: ChangesScope::Uncommitted,
                path: "lib.rs".into(),
                from: None,
            },
            Command::WriteFile {
                root,
                path: "lib.rs".into(),
                text: String::new(),
                version: None,
            },
            Command::SearchFiles {
                root,
                query: "lib".into(),
                show_hidden: false,
            },
            Command::FindFiles {
                root,
                paths: vec!["lib.rs".into()],
            },
            Command::CreateEntry {
                root,
                path: "new.rs".into(),
                directory: false,
            },
            Command::RenameEntry {
                root,
                path: "new.rs".into(),
                name: "old.rs".into(),
            },
            Command::TrashEntry {
                root,
                path: "old.rs".into(),
            },
            Command::GetImage {
                root,
                link: "logo.png".into(),
            },
            Command::ListBranches { root },
            Command::SwitchBranch {
                root,
                name: "main".into(),
                remote: false,
            },
            Command::CreateBranch {
                root,
                name: "topic".into(),
            },
            Command::RenameWorktreeBranch {
                thread_id,
                prefix: "kune/".into(),
                name: "topic".into(),
            },
            Command::OpenTerminal {
                terminal_id: TerminalId::generate(),
                root: None,
                folder: None,
                size: TerminalSize { cols: 80, rows: 24 },
            },
            Command::CloseTerminal {
                terminal_id: TerminalId::generate(),
            },
            Command::Unknown,
        ]
    }

    #[test]
    fn a_remote_device_may_do_everything_but_sign_in() {
        for command in every_command() {
            let result = check(remote(), &command);
            let signing_in = matches!(
                command,
                Command::SignIn { .. }
                    | Command::SubmitSignInCode { .. }
                    | Command::CancelSignIn { .. }
            );
            match result {
                Ok(()) => assert!(!signing_in, "{command:?} should be denied"),
                Err(error) => {
                    assert!(signing_in, "{command:?} should be allowed");
                    assert_eq!(error.code(), ErrorCode::Forbidden);
                }
            }
        }
    }
}
