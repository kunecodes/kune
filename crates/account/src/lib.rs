mod api;
mod callback;
mod error;
mod pkce;
mod store;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use futures::{FutureExt as _, channel::oneshot, future::Shared};
use gpui::{App, AppContext as _, Context, Entity, Global, Image, ImageFormat, Task, actions};
use protocol::{DeviceId, PublicKey};
use ui::{Toast, ToastKind};

pub use api::{DeviceRef, User};
pub use error::AccountError;
pub use store::Profile;

use api::{Api, TokenResponse};
use callback::Callback;
use pkce::Pkce;

actions!(account, [SignIn, SignOut, CancelSignIn]);

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub public_key: PublicKey,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountState {
    SignedOut,
    SigningIn,
    SignedIn(Profile),
}

pub struct Account {
    api: Api,
    device: Arc<DeviceInfo>,
    profile_path: PathBuf,
    state: AccountState,
    error: Option<AccountError>,
    session: Option<Session>,
    // Bumped by sign-in and sign-out, so answers to anything started before are dropped.
    generation: u64,
    sign_in: Option<PendingSignIn>,
    refreshing: Option<Shared<Task<Result<String, AccountError>>>>,
    deleting: bool,
    avatar: Option<Arc<Image>>,
    avatar_url: Option<String>,
    avatar_task: Option<Task<()>>,
}

struct Session {
    access: String,
    expiry: Expiry,
    refresh: String,
}

// Monotonic time stops during sleep on macOS and Linux, and the wall clock can be set back, so
// the first to run out counts.
struct Expiry {
    monotonic: Instant,
    wall: SystemTime,
}

impl Expiry {
    fn after(lifetime: Duration) -> Self {
        Self {
            monotonic: Instant::now() + lifetime,
            wall: SystemTime::now() + lifetime,
        }
    }

    fn is_current(&self) -> bool {
        self.is_current_at(Instant::now(), SystemTime::now())
    }

    fn is_current_at(&self, monotonic: Instant, wall: SystemTime) -> bool {
        self.monotonic > monotonic + EXPIRY_MARGIN && self.wall > wall + EXPIRY_MARGIN
    }
}

struct PendingSignIn {
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

struct GlobalAccount(Entity<Account>);

impl Global for GlobalAccount {}

pub fn server_url() -> String {
    std::env::var("KUNE_SERVER_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| {
            if cfg!(debug_assertions) {
                "http://localhost:8787".into()
            } else {
                "https://api.kune.codes".into()
            }
        })
}

pub fn init(device: DeviceInfo, cx: &mut App) {
    let account =
        cx.new(|cx| Account::new(device, &server_url(), paths::account_file().into(), cx));
    cx.set_global(GlobalAccount(account));
    cx.on_action(|_: &SignIn, cx| Account::global(cx).update(cx, |this, cx| this.sign_in(cx)));
    cx.on_action(|_: &CancelSignIn, cx| {
        Account::global(cx).update(cx, |this, cx| this.cancel_sign_in(cx))
    });
    cx.on_action(|_: &SignOut, cx| Account::global(cx).update(cx, |this, cx| this.sign_out(cx)));
}

impl Account {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalAccount>().0.clone()
    }

    pub fn new(
        device: DeviceInfo,
        server: &str,
        profile_path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let api = Api::new(server);
        let profile =
            store::load_profile(&profile_path).filter(|profile| profile.server == api.base());
        let resume = profile.is_some();
        let mut this = Self {
            api,
            device: Arc::new(device),
            profile_path,
            state: profile.map_or(AccountState::SignedOut, AccountState::SignedIn),
            error: None,
            session: None,
            generation: 0,
            sign_in: None,
            refreshing: None,
            deleting: false,
            avatar: None,
            avatar_url: None,
            avatar_task: None,
        };
        this.load_avatar(cx);
        if resume {
            let refresh = this.access_token(cx);
            cx.spawn(async move |_, _| {
                if let Err(error) = refresh.await {
                    tracing::warn!(%error, "couldn't resume the account session");
                }
            })
            .detach();
        }
        this
    }

    pub fn state(&self) -> &AccountState {
        &self.state
    }

    pub fn profile(&self) -> Option<&Profile> {
        match &self.state {
            AccountState::SignedIn(profile) => Some(profile),
            _ => None,
        }
    }

    pub fn avatar(&self) -> Option<Arc<Image>> {
        self.avatar.clone()
    }

    pub fn error(&self) -> Option<&AccountError> {
        self.error.as_ref()
    }

    pub fn deleting(&self) -> bool {
        self.deleting
    }

    pub fn server(&self) -> &str {
        self.api.base()
    }

    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, AccountState::SignedIn(_)) {
            return;
        }
        self.cancel_pending();
        self.generation += 1;
        let callback = match Callback::bind() {
            Ok(callback) => callback,
            Err(error) => {
                self.fail(AccountError::Callback(error.to_string()), cx);
                return;
            }
        };
        let pkce = Pkce::generate();
        let redirect_uri = callback.redirect_uri();
        cx.open_url(
            &self
                .api
                .sign_in_url(&pkce.challenge, &redirect_uri, &pkce.state),
        );

        let cancelled = Arc::new(AtomicBool::new(false));
        let (tx, rx) = oneshot::channel();
        let flag = cancelled.clone();
        let api = self.api.clone();
        let device = self.device.clone();
        // Waiting for the browser can take minutes, too long to hold a background executor thread.
        std::thread::spawn(move || {
            let result = callback
                .wait(&pkce.state, &flag, Instant::now() + SIGN_IN_TIMEOUT)
                .and_then(|code| api.exchange_code(&code, &pkce.verifier, &redirect_uri, &device));
            _ = tx.send(result);
        });
        let generation = self.generation;
        let task = cx.spawn(async move |this, cx| {
            let result = rx.await.unwrap_or(Err(AccountError::Cancelled));
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.sign_in = None;
                match result {
                    Ok(tokens) => {
                        Toast::new(
                            ToastKind::Success,
                            format!("Signed in as {}", tokens.user.email),
                        )
                        .show(cx);
                        this.signed_in(tokens, cx);
                    }
                    Err(AccountError::Cancelled) => {}
                    Err(error) => this.fail(error, cx),
                }
            })
            .ok();
        });
        self.state = AccountState::SigningIn;
        self.error = None;
        self.sign_in = Some(PendingSignIn {
            cancelled,
            _task: task,
        });
        cx.notify();
    }

    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.sign_in.is_some() {
            self.cancel_pending();
            self.generation += 1;
            self.state = AccountState::SignedOut;
            cx.notify();
        }
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, AccountState::SignedOut) {
            return;
        }
        self.cancel_pending();
        let session = self.session.take();
        let api = self.api.clone();
        let path = self.profile_path.clone();
        self.reset(cx);
        cx.background_spawn(async move {
            end_session(&api, session);
            forget(&path);
        })
        .detach();
    }

    // Deletes the account on the server, which signs out all its devices, then signs out here.
    pub fn delete(&mut self, cx: &mut Context<Self>) {
        if self.deleting || !matches!(self.state, AccountState::SignedIn(_)) {
            return;
        }
        self.deleting = true;
        let generation = self.generation;
        let api = self.api.clone();
        let token = self.access_token(cx);
        cx.spawn(async move |this, cx| {
            let result = match token.await {
                Ok(token) => {
                    cx.background_spawn(async move { api.delete_user(&token) })
                        .await
                }
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                match &result {
                    Ok(()) => Toast::new(ToastKind::Success, "Account deleted").show(cx),
                    Err(error) => {
                        tracing::warn!(%error, "couldn't delete the account");
                        Toast::new(ToastKind::Error, "Couldn't delete your account")
                            .description(error.to_string())
                            .show(cx)
                    }
                };
                if this.generation != generation {
                    return;
                }
                this.deleting = false;
                if result.is_ok() {
                    let path = this.profile_path.clone();
                    this.reset(cx);
                    cx.background_spawn(async move { forget(&path) }).detach();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn access_token(&mut self, cx: &mut Context<Self>) -> Task<Result<String, AccountError>> {
        if matches!(self.state, AccountState::SignedOut) {
            return Task::ready(Err(AccountError::SignedOut));
        }
        if let Some(session) = &self.session
            && session.expiry.is_current()
        {
            return Task::ready(Ok(session.access.clone()));
        }
        let refreshing = match &self.refreshing {
            Some(refreshing) => refreshing.clone(),
            None => {
                let refreshing = self.refresh(cx);
                self.refreshing = Some(refreshing.clone());
                refreshing
            }
        };
        cx.spawn(async move |_, _| refreshing.await)
    }

    // A token other than `rejected`, which the server refused before it was due to expire.
    pub fn replace_token(
        &mut self,
        rejected: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, AccountError>> {
        if let Some(session) = &mut self.session
            && session.access == rejected
        {
            session.expiry = Expiry::after(Duration::ZERO);
        }
        self.access_token(cx)
    }

    // In the account's device directory. `accepts_remote` only for this device.
    pub fn update_device(
        &mut self,
        id: DeviceId,
        name: Option<String>,
        accepts_remote: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let mut body = serde_json::Map::new();
        if let Some(name) = name {
            body.insert("name".into(), name.into());
        }
        if let Some(accepts_remote) = accepts_remote {
            body.insert("accepts_remote".into(), accepts_remote.into());
        }
        let body = serde_json::Value::Object(body);
        let api = self.api.clone();
        let token = self.access_token(cx);
        cx.spawn(async move |_, cx| {
            let token = token.await?;
            cx.background_spawn(async move { api.update_device(&token, id, &body) })
                .await
        })
    }

    // Removes another device from the account: its sessions end and hosts drop its trust.
    pub fn remove_device(
        &mut self,
        id: DeviceId,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        let api = self.api.clone();
        let token = self.access_token(cx);
        cx.spawn(async move |_, cx| {
            let token = token.await?;
            cx.background_spawn(async move { api.remove_device(&token, id) })
                .await
        })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Shared<Task<Result<String, AccountError>>> {
        let api = self.api.clone();
        let current = self.session.as_ref().map(|session| session.refresh.clone());
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let token = match current {
                        Some(token) => token,
                        None => store::load_refresh_token()?.ok_or(AccountError::SignedOut)?,
                    };
                    api.refresh(&token)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return Err(AccountError::SignedOut);
                }
                this.refreshing = None;
                match result {
                    Ok(tokens) => {
                        let access = tokens.access_token.clone();
                        this.signed_in(tokens, cx);
                        Ok(access)
                    }
                    Err(error) => {
                        if error.ends_session() {
                            let path = this.profile_path.clone();
                            this.reset(cx);
                            cx.background_spawn(async move { forget(&path) }).detach();
                        }
                        this.error = Some(error.clone());
                        cx.notify();
                        Err(error)
                    }
                }
            })
            .unwrap_or(Err(AccountError::SignedOut))
        })
        .shared()
    }

    fn signed_in(&mut self, tokens: TokenResponse, cx: &mut Context<Self>) {
        let profile = Profile {
            server: self.api.base().to_owned(),
            user: tokens.user,
            device: tokens.device,
        };
        let path = self.profile_path.clone();
        let saved = profile.clone();
        let refresh = tokens.refresh_token.clone();
        cx.background_spawn(async move {
            // The server has already rotated the old token, so a failed save means signing in
            // again next launch; keep going with the tokens in memory.
            if let Err(error) = store::save_refresh_token(&refresh) {
                tracing::error!(%error, "couldn't save the refresh token");
            }
            if let Err(error) = store::save_profile(&path, &saved) {
                tracing::error!(%error, ?path, "couldn't save the account file");
            }
        })
        .detach();
        self.session = Some(Session {
            access: tokens.access_token,
            expiry: Expiry::after(Duration::from_secs(tokens.expires_in)),
            refresh: tokens.refresh_token,
        });
        self.state = AccountState::SignedIn(profile);
        self.error = None;
        self.load_avatar(cx);
        cx.notify();
    }

    fn load_avatar(&mut self, cx: &mut Context<Self>) {
        let url = self
            .profile()
            .and_then(|profile| profile.user.avatar_url.clone());
        if url == self.avatar_url {
            return;
        }
        self.avatar = None;
        self.avatar_url = url.clone();
        let Some(url) = url else {
            self.avatar_task = None;
            return;
        };
        let api = self.api.clone();
        self.avatar_task = Some(cx.spawn(async move |this, cx| {
            let fetch = url.clone();
            let result = cx
                .background_spawn(async move { api.fetch_image(&avatar_size(&fetch)) })
                .await;
            this.update(cx, |this, cx| {
                this.avatar_task = None;
                if this.avatar_url.as_deref() != Some(url.as_str()) {
                    return;
                }
                match result {
                    Ok((media_type, bytes)) => match ImageFormat::from_mime_type(&media_type) {
                        Some(format) => {
                            this.avatar = Some(Arc::new(Image::from_bytes(format, bytes)));
                            cx.notify();
                        }
                        None => tracing::warn!(media_type, "avatar isn't an image GPUI draws"),
                    },
                    Err(error) => tracing::warn!(%error, "couldn't load the avatar"),
                }
            })
            .ok();
        }));
    }

    fn fail(&mut self, error: AccountError, cx: &mut Context<Self>) {
        tracing::warn!(%error, "sign-in failed");
        Toast::new(ToastKind::Error, "Couldn't sign in")
            .description(error.to_string())
            .show(cx);
        self.state = AccountState::SignedOut;
        self.error = Some(error);
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.session = None;
        self.refreshing = None;
        self.deleting = false;
        self.state = AccountState::SignedOut;
        self.error = None;
        self.load_avatar(cx);
        cx.notify();
    }

    fn cancel_pending(&mut self) {
        if let Some(pending) = self.sign_in.take() {
            pending.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

fn end_session(api: &Api, session: Option<Session>) {
    let access = match session {
        Some(session) if session.expiry.is_current() => Some(session.access),
        session => session
            .map(|session| session.refresh)
            .or_else(|| store::load_refresh_token().ok().flatten())
            .and_then(|token| api.refresh(&token).ok())
            .map(|tokens| tokens.access_token),
    };
    if let Some(access) = access
        && let Err(error) = api.logout(&access)
    {
        tracing::warn!(%error, "couldn't end the session on the server");
    }
}

fn forget(path: &std::path::Path) {
    if let Err(error) = store::delete_refresh_token() {
        tracing::warn!(%error, "couldn't delete the refresh token");
    }
    if let Err(error) = store::delete_profile(path) {
        tracing::warn!(%error, ?path, "couldn't delete the account file");
    }
}

// GitHub serves any size; the app shows it at most 32px on a 2x screen.
fn avatar_size(url: &str) -> String {
    if url.starts_with("https://avatars.githubusercontent.com/") {
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}s=64")
    } else {
        url.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_expires_during_sleep() {
        let hour = Duration::from_secs(60 * 60);
        let expiry = Expiry::after(hour);
        let (monotonic, wall) = (Instant::now(), SystemTime::now());

        assert!(expiry.is_current_at(monotonic, wall));
        assert!(!expiry.is_current_at(monotonic, wall + 2 * hour));
        assert!(!expiry.is_current_at(monotonic + 2 * hour, wall));
    }
}
