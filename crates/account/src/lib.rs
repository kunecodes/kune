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
    time::{Duration, Instant},
};

use futures::{FutureExt as _, channel::oneshot, future::Shared};
use gpui::{App, AppContext as _, Context, Entity, Global, Image, ImageFormat, Task, actions};
use keymap::Command;
use protocol::{DeviceId, PublicKey};
use ui::{Toast, ToastKind};

pub use api::{Device, DeviceRef, User};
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
    avatar: Option<Arc<Image>>,
    avatar_url: Option<String>,
    avatar_task: Option<Task<()>>,
}

struct Session {
    access: String,
    expires_at: Instant,
    refresh: String,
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
                "https://kune.codes".into()
            }
        })
}

/// Call after `keymap::init`.
pub fn init(device: DeviceInfo, cx: &mut App) {
    let account =
        cx.new(|cx| Account::new(device, &server_url(), paths::account_file().into(), cx));
    cx.set_global(GlobalAccount(account));
    cx.on_action(|_: &SignIn, cx| Account::global(cx).update(cx, |this, cx| this.sign_in(cx)));
    cx.on_action(|_: &CancelSignIn, cx| {
        Account::global(cx).update(cx, |this, cx| this.cancel_sign_in(cx))
    });
    cx.on_action(|_: &SignOut, cx| Account::global(cx).update(cx, |this, cx| this.sign_out(cx)));
    keymap::register(
        cx,
        [
            Command::new("Sign in", SignIn)
                .description("Signs in to your Kune account in the browser")
                .group("Account"),
            Command::new("Cancel sign-in", CancelSignIn)
                .description("Stops waiting for the browser sign-in")
                .group("Account"),
            Command::new("Sign out", SignOut)
                .description("Signs this device out of your Kune account")
                .group("Account"),
        ],
    );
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

    pub fn access_token(&mut self, cx: &mut Context<Self>) -> Task<Result<String, AccountError>> {
        if matches!(self.state, AccountState::SignedOut) {
            return Task::ready(Err(AccountError::SignedOut));
        }
        if let Some(session) = &self.session
            && session.expires_at > Instant::now() + EXPIRY_MARGIN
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
                        if error.is_rejected() || matches!(error, AccountError::SignedOut) {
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

    // For a token the server turned down: the next `access_token` refreshes first, and signs out
    // if the session is gone.
    pub fn expire_access_token(&mut self, token: &str) {
        if let Some(session) = &mut self.session
            && session.access == token
        {
            session.expires_at = Instant::now();
        }
    }

    pub fn devices(&mut self, cx: &mut Context<Self>) -> Task<Result<Vec<Device>, AccountError>> {
        self.authorized(cx, |api, token| api.devices(token))
    }

    pub fn rename_device(
        &mut self,
        id: String,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Device, AccountError>> {
        let renamed = self.authorized(cx, move |api, token| api.rename_device(token, &id, &name));
        cx.spawn(async move |this, cx| {
            let device = renamed.await?;
            this.update(cx, |this, cx| this.device_renamed(&device, cx))
                .ok();
            Ok(device)
        })
    }

    pub fn remove_device(
        &mut self,
        id: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), AccountError>> {
        self.authorized(cx, move |api, token| api.remove_device(token, &id))
    }

    // Runs `request` off the main thread with an access token. A token the server ended early
    // (this device was signed out elsewhere) is expired and the request tried once more, so a
    // dead session ends in a refresh that signs out.
    fn authorized<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        request: impl Fn(&Api, &str) -> Result<T, AccountError> + Send + Sync + 'static,
    ) -> Task<Result<T, AccountError>> {
        let api = self.api.clone();
        let request = Arc::new(request);
        let token = self.access_token(cx);
        cx.spawn(async move |this, cx| {
            let token = token.await?;
            let first = {
                let (api, request, token) = (api.clone(), request.clone(), token.clone());
                cx.background_spawn(async move { request(&api, &token) })
                    .await
            };
            if !matches!(first, Err(AccountError::Unauthorized)) {
                return first;
            }
            let token = this
                .update(cx, |this, cx| {
                    this.expire_access_token(&token);
                    this.access_token(cx)
                })
                .map_err(|_| AccountError::SignedOut)?
                .await?;
            cx.background_spawn(async move { request(&api, &token) })
                .await
        })
    }

    fn device_renamed(&mut self, device: &Device, cx: &mut Context<Self>) {
        let AccountState::SignedIn(profile) = &mut self.state else {
            return;
        };
        if profile.device.id != device.id || profile.device.name == device.name {
            return;
        }
        profile.device.name = device.name.clone();
        let (path, saved) = (self.profile_path.clone(), profile.clone());
        cx.background_spawn(async move {
            if let Err(error) = store::save_profile(&path, &saved) {
                tracing::error!(%error, ?path, "couldn't save the account file");
            }
        })
        .detach();
        cx.notify();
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
            expires_at: Instant::now() + Duration::from_secs(tokens.expires_in),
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
        Some(session) if session.expires_at > Instant::now() + EXPIRY_MARGIN => {
            Some(session.access)
        }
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

// GitHub serves any size; the rail shows it at most 32px on a 2x screen.
fn avatar_size(url: &str) -> String {
    if url.starts_with("https://avatars.githubusercontent.com/") {
        let separator = if url.contains('?') { '&' } else { '?' };
        format!("{url}{separator}s=64")
    } else {
        url.to_owned()
    }
}
