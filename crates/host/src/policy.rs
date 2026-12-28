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
