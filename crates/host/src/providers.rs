use std::sync::Arc;

use protocol::{HarnessActivity, HarnessId, Reply};
use tokio::sync::oneshot;

use crate::{
    HostError,
    harness::{CodeSubmitter, Harness, HarnessError, SignIn},
    shared::{Core, Shared},
    usage,
};

pub(crate) struct ActiveSignIn {
    // Tells this sign-in from a later one, so a stale task can't end the new one.
    token: u64,
    code: Option<CodeSubmitter>,
    // Dropping it cancels the sign-in.
    _cancel: oneshot::Sender<()>,
}

pub(crate) async fn refresh(core: &Shared, harness: Option<HarnessId>) -> Result<Reply, HostError> {
    let ids = core
        .with(move |core| match harness {
            Some(id) => available(core, &id).map(|_| vec![id]),
            None => Ok(core.harness_infos().into_iter().map(|h| h.id).collect()),
        })
        .await??;
    let tasks: Vec<_> = (ids.into_iter())
        .map(|id| tokio::spawn(refresh_one(core.clone(), id)))
        .collect();
    for task in tasks {
        let _ = task.await;
    }
    Ok(Reply::Ok)
}

pub(crate) async fn load(core: Shared) {
    let Ok(harnesses) = core.with(|core| core.harnesses()).await else {
        return;
    };
    for (id, harness) in harnesses {
        let core = core.clone();
        tokio::spawn(async move {
            if harness.load().await {
                let _ = core.with(move |core| core.update_status(&id, |_| {})).await;
            }
        });
    }
}

// Skipped while the harness is busy: whatever it's doing checks again when it's done.
pub(crate) async fn refresh_one(core: Shared, id: HarnessId) {
    let harness = core
        .with({
            let id = id.clone();
            move |core| {
                let harness = core.harness(&id)?;
                if core.status(&id).activity.is_some() {
                    return None;
                }
                core.update_status(&id, |s| s.activity = Some(HarnessActivity::Checking));
                Some(harness)
            }
        })
        .await;
    let Ok(Some(harness)) = harness else {
        return;
    };
    let (check, latest) = tokio::join!(harness.check(), harness.latest_version());
    let latest = latest
        .inspect_err(
            |error| tracing::debug!(harness = %id, %error, "couldn't get the latest version"),
        )
        .ok();
    let signed_out = (check.account.as_ref()).is_some_and(|account| !account.signed_in);
    let _ = core
        .with({
            let id = id.clone();
            move |core| {
                core.update_status(&id, |status| {
                    status.checked = true;
                    if status.activity == Some(HarnessActivity::Checking) {
                        status.activity = None;
                    }
                    status.account = check.account;
                    status.error = check.error;
                    if let Some(latest) = latest {
                        status.latest_version = latest;
                    }
                });
                if signed_out {
                    usage::forget(core, &id);
                }
            }
        })
        .await;
    if !signed_out {
        usage::refresh(core, id).await;
    }
}

pub(crate) async fn sign_in(core: &Shared, id: HarnessId) -> Result<Reply, HostError> {
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (harness, token) = core
        .with({
            let id = id.clone();
            move |core| {
                let activity = HarnessActivity::SigningIn {
                    url: None,
                    takes_code: false,
                };
                let harness = begin(core, &id, activity)?;
                let token = core.next_sign_in();
                let active = ActiveSignIn {
                    token,
                    code: None,
                    _cancel: cancel_tx,
                };
                core.sign_ins.insert(id, active);
                Ok::<_, HostError>((harness, token))
            }
        })
        .await??;
    tokio::spawn(run_sign_in(core.clone(), id, harness, token, cancel_rx));
    Ok(Reply::Ok)
}

async fn run_sign_in(
    core: Shared,
    id: HarnessId,
    harness: Arc<dyn Harness>,
    token: u64,
    mut cancel: oneshot::Receiver<()>,
) {
    let started = tokio::select! {
        started = harness.sign_in() => started,
        _ = &mut cancel => return,
    };
    let SignIn { url, code, done } = match started {
        Ok(sign_in) => sign_in,
        Err(error) => return finish_sign_in(core, id, token, Err(error)).await,
    };
    let shown = core
        .with({
            let id = id.clone();
            move |core| {
                let Some(active) = core.sign_ins.get_mut(&id).filter(|a| a.token == token) else {
                    return false;
                };
                let takes_code = code.is_some();
                active.code = code;
                core.update_status(&id, |status| {
                    status.activity = Some(HarnessActivity::SigningIn { url, takes_code })
                });
                true
            }
        })
        .await;
    if !matches!(shown, Ok(true)) {
        return;
    }
    let result = tokio::select! {
        result = done => result,
        _ = &mut cancel => return,
    };
    finish_sign_in(core, id, token, result).await;
}

async fn finish_sign_in(core: Shared, id: HarnessId, token: u64, result: Result<(), HarnessError>) {
    let error = result.err().map(|error| error.to_string());
    let signed_in = error.is_none();
    let current = core
        .with({
            let id = id.clone();
            move |core| {
                if !core.sign_ins.get(&id).is_some_and(|a| a.token == token) {
                    return false;
                }
                core.sign_ins.remove(&id);
                core.update_status(&id, |status| {
                    status.activity = None;
                    status.error = error;
                });
                true
            }
        })
        .await;
    if signed_in && matches!(current, Ok(true)) {
        refresh_one(core, id).await;
    }
}

pub(crate) async fn submit_code(
    core: &Shared,
    id: HarnessId,
    code: String,
) -> Result<Reply, HostError> {
    let submit = core
        .with(move |core| core.sign_ins.get(&id).and_then(|a| a.code.clone()))
        .await?
        .ok_or_else(|| HostError::InvalidState("no sign-in is waiting for a code".into()))?;
    submit(code).await?;
    Ok(Reply::Ok)
}

pub(crate) async fn cancel_sign_in(core: &Shared, id: HarnessId) -> Result<Reply, HostError> {
    core.with(move |core| {
        available(core, &id)?;
        if core.sign_ins.remove(&id).is_some() {
            core.update_status(&id, |status| status.activity = None);
        }
        Ok(Reply::Ok)
    })
    .await?
}

pub(crate) async fn sign_out(core: &Shared, id: HarnessId) -> Result<Reply, HostError> {
    let harness = core
        .with({
            let id = id.clone();
            move |core| begin(core, &id, HarnessActivity::SigningOut)
        })
        .await??;
    let result = harness.sign_out().await;
    end(core, &id, result.as_ref().err()).await;
    refresh_one(core.clone(), id).await;
    result?;
    Ok(Reply::Ok)
}

pub(crate) async fn update(core: &Shared, id: HarnessId) -> Result<Reply, HostError> {
    let harness = core
        .with({
            let id = id.clone();
            move |core| begin(core, &id, HarnessActivity::Updating)
        })
        .await??;
    let core = core.clone();
    tokio::spawn(async move {
        let result = harness.update().await;
        if let Err(error) = &result {
            tracing::warn!(harness = %id, %error, "update failed");
        }
        end(&core, &id, result.as_ref().err()).await;
        // A check would replace the error.
        if result.is_ok() {
            refresh_one(core, id).await;
        }
    });
    Ok(Reply::Ok)
}

fn available(core: &Core, id: &HarnessId) -> Result<Arc<dyn Harness>, HostError> {
    core.harness(id)
        .ok_or_else(|| HostError::InvalidState(format!("harness {id} is not available")))
}

// One thing at a time, though a check can be overtaken: it won't clear what replaced it.
fn begin(
    core: &mut Core,
    id: &HarnessId,
    activity: HarnessActivity,
) -> Result<Arc<dyn Harness>, HostError> {
    let harness = available(core, id)?;
    if let Some(busy) = core.status(id).activity.and_then(|a| doing(&a)) {
        let name = harness.info().name;
        return Err(HostError::InvalidState(format!("{name} is {busy}")));
    }
    core.update_status(id, |status| {
        status.activity = Some(activity);
        status.error = None;
    });
    Ok(harness)
}

async fn end(core: &Shared, id: &HarnessId, error: Option<&HarnessError>) {
    let id = id.clone();
    let error = error.map(ToString::to_string);
    let _ = core
        .with(move |core| {
            core.update_status(&id, |status| {
                status.activity = None;
                status.error = error;
            })
        })
        .await;
}

fn doing(activity: &HarnessActivity) -> Option<&'static str> {
    match activity {
        HarnessActivity::Checking => None,
        HarnessActivity::SigningIn { .. } => Some("signing in"),
        HarnessActivity::SigningOut => Some("signing out"),
        HarnessActivity::Updating => Some("updating"),
        HarnessActivity::Unknown => Some("busy"),
    }
}
