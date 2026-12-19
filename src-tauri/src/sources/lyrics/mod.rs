mod playback;
mod transport;
mod worker;

#[cfg(test)]
mod tests;

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{runtime::Handle, sync::watch, task::JoinHandle, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::{
    config::{parse_service_origin, LyricsAuthMode, LyricsDisplayMode, LyricsOverlayConfig},
    security::lyrics::{CredentialScope, LyricsCredentialStore, Secret},
};

pub(crate) use playback::{Phase, Snapshot};
use transport::{Failure, Transport};

const STORAGE_ERROR: &str = "歌词凭据存储不可用";
const SETTINGS_CHANGED: &str = "歌词设置已变化，请重试";
const NEEDS_ADDRESS: &str = "请先设置歌词服务地址";
const INVALID_CREDENTIAL: &str = "歌词凭据无效";

#[derive(PartialEq, Eq)]
struct Settings {
    enabled: bool,
    scope: Option<CredentialScope>,
    bot_id: Option<String>,
    display_mode: LyricsDisplayMode,
}

impl From<&LyricsOverlayConfig> for Settings {
    fn from(config: &LyricsOverlayConfig) -> Self {
        Self {
            enabled: config.enabled,
            scope: config
                .service_url
                .as_deref()
                .and_then(|url| parse_service_origin(url).ok())
                .map(|origin| CredentialScope {
                    origin,
                    mode: config.auth_mode,
                }),
            bot_id: config.bot_id.clone(),
            display_mode: config.display_mode,
        }
    }
}

pub(crate) struct LyricsRuntime {
    executor: Handle,
    vault: Option<LyricsCredentialStore>,
    closing: CancellationToken,
    state: Mutex<State>,
    credential_writes: Mutex<()>,
    projections: watch::Sender<watch::Receiver<Snapshot>>,
}

struct State {
    config_revision: u64,
    settings: Settings,
    edit: CancellationToken,
    active: Option<(CancellationToken, JoinHandle<()>)>,
    snapshots: watch::Receiver<Snapshot>,
}

impl LyricsRuntime {
    pub(crate) fn new(
        executor: Handle,
        vault: Option<LyricsCredentialStore>,
        config: &LyricsOverlayConfig,
    ) -> Self {
        let closing = CancellationToken::new();
        let snapshots = watch::channel(Snapshot::hidden(Phase::Disabled, false)).1;
        let runtime = Self {
            projections: watch::channel(snapshots.clone()).0,
            executor,
            vault,
            state: Mutex::new(State {
                config_revision: 0,
                settings: config.into(),
                active: None,
                snapshots,
                edit: closing.child_token(),
            }),
            closing,
            credential_writes: Mutex::new(()),
        };
        runtime.restart(&mut runtime.state());
        runtime
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        self.state().snapshots.borrow().clone()
    }

    pub(crate) fn subscribe(
        &self,
    ) -> (
        watch::Receiver<watch::Receiver<Snapshot>>,
        CancellationToken,
    ) {
        (self.projections.subscribe(), self.closing.clone())
    }

    pub(crate) fn sync_config(&self, revision: u64, config: &LyricsOverlayConfig) {
        let mut state = self.state();
        if revision <= state.config_revision || self.closing.is_cancelled() {
            return;
        }
        state.config_revision = revision;
        let next = Settings::from(config);
        if state.settings.scope != next.scope {
            self.replace_edit(&mut state);
        }
        if state.settings != next {
            state.settings = next;
            self.restart(&mut state);
        }
    }

    pub(crate) fn reconnect(&self) -> Result<(), String> {
        let mut state = self.state();
        if self.closing.is_cancelled() {
            return Err(SETTINGS_CHANGED.into());
        }
        self.restart(&mut state);
        Ok(())
    }

    fn restart(&self, state: &mut State) {
        if let Some((cancel, task)) = state.active.take() {
            cancel.cancel();
            task.abort();
        }
        if self.closing.is_cancelled() {
            return;
        }
        let enabled = state.settings.enabled;
        let initial = if enabled {
            Phase::NeedsConfiguration
        } else {
            Phase::Disabled
        };
        let (sender, receiver) = watch::channel(Snapshot::hidden(initial, false));
        // Each worker owns its own sender, so a superseded worker cannot publish to this receiver.
        state.snapshots = receiver.clone();
        self.projections.send_replace(receiver);
        let Some(scope) = state.settings.scope.clone() else {
            return;
        };
        let Some(vault) = self.vault.clone() else {
            if enabled {
                worker::publish(&sender, Snapshot::hidden(Phase::NeedsCredential, false));
            }
            return;
        };
        let bot = state.settings.bot_id.clone();
        let mode = state.settings.display_mode;
        let cancel = self.closing.child_token();
        let task_cancel = cancel.clone();
        let executor = self.executor.clone();
        let task = self.executor.spawn(async move {
            let work = async {
                // DPAPI and disk I/O are isolated from the WebView and the async worker.
                let load_scope = scope.clone();
                let token = executor
                    .spawn_blocking(move || vault.load(&load_scope))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
                if !enabled {
                    worker::publish(&sender, Snapshot::hidden(Phase::Disabled, token.is_some()));
                } else if let Some(token) = token {
                    worker::run(scope, token, bot, mode, &sender, || {
                        rand::random_range(0.8..=1.2)
                    })
                    .await;
                } else {
                    worker::publish(&sender, Snapshot::hidden(Phase::NeedsCredential, false));
                }
            };
            tokio::select! {
                biased;
                _ = task_cancel.cancelled() => {}
                _ = work => {}
            }
        });
        state.active = Some((cancel, task));
    }

    fn replace_edit(&self, state: &mut State) -> CancellationToken {
        state.edit.cancel();
        state.edit = self.closing.child_token();
        state.edit.clone()
    }

    pub(crate) async fn set_credential(
        self: &Arc<Self>,
        mode: LyricsAuthMode,
        input: CredentialInput,
        expected_origin: Option<reqwest::Url>,
    ) -> Result<(), String> {
        let vault = self.vault.clone().ok_or(STORAGE_ERROR)?;
        let (scope, edit) = {
            let mut state = self.state();
            let scope = state.settings.scope.clone().ok_or(NEEDS_ADDRESS)?;
            if self.closing.is_cancelled()
                || scope.mode != mode
                || expected_origin
                    .as_ref()
                    .is_some_and(|origin| origin != &scope.origin)
            {
                return Err(SETTINGS_CHANGED.into());
            }
            (scope, self.replace_edit(&mut state))
        };
        let transport = Transport::new(scope.clone()).map_err(credential_error)?;
        let token = match input {
            CredentialInput::ApiKey(token) => token,
            CredentialInput::Session { username, password } => {
                tokio::select! {
                    biased;
                    _ = edit.cancelled() => return Err(SETTINGS_CHANGED.into()),
                    result = transport.login(&username, &password) => result.map_err(credential_error)?,
                }
            }
        };
        if !token.valid_token(mode) {
            return Err(INVALID_CREDENTIAL.into());
        }
        self.write_credential(edit, move || vault.save(&scope, &token))
            .await
    }

    pub(crate) async fn clear_credential(self: &Arc<Self>) -> Result<(), String> {
        let vault = self.vault.clone().ok_or(STORAGE_ERROR)?;
        let edit = self.replace_edit(&mut self.state());
        self.write_credential(edit, move || vault.clear()).await
    }

    async fn write_credential(
        self: &Arc<Self>,
        edit: CancellationToken,
        write: impl FnOnce() -> Result<(), crate::security::SecurityError> + Send + 'static,
    ) -> Result<(), String> {
        let runtime = Arc::clone(self);
        self.executor
            .spawn_blocking(move || {
                // Serialize committed disk operations without holding the worker/state lock during I/O.
                let _write_guard = runtime
                    .credential_writes
                    .lock()
                    .map_err(|_| STORAGE_ERROR)?;
                if edit.is_cancelled() {
                    return Err(SETTINGS_CHANGED);
                }
                write().map_err(|_| STORAGE_ERROR)?;
                let mut state = runtime.state();
                if !runtime.closing.is_cancelled() {
                    runtime.restart(&mut state);
                }
                Ok(())
            })
            .await
            .map_err(|_| STORAGE_ERROR)??;
        Ok(())
    }

    pub(crate) async fn shutdown(&self) {
        self.closing.cancel();
        let active = {
            let mut state = self.state();
            state.snapshots = watch::channel(Snapshot::hidden(Phase::Disabled, false)).1;
            state.active.take()
        };
        if let Some((_, mut task)) = active {
            if timeout(Duration::from_secs(1), &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}

impl Drop for LyricsRuntime {
    fn drop(&mut self) {
        self.closing.cancel();
    }
}

pub(crate) enum CredentialInput {
    ApiKey(Secret),
    Session { username: Secret, password: Secret },
}

fn credential_error(failure: Failure) -> String {
    match failure {
        Failure::UnsafeOrigin => "非环回歌词服务须使用 HTTPS",
        Failure::Authentication => "歌词服务拒绝授权",
        Failure::Timeout => "歌词服务请求超时",
        _ => "歌词服务请求失败",
    }
    .into()
}
