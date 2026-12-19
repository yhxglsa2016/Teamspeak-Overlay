mod decode;
mod local;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use tauri::{State, WebviewWindow};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    domain::{ChannelMember, ConnectionKey, ConnectionSource, DecimalId, SyncState},
    voice::VoiceStateStore,
    window_auth::WindowRole,
};

const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct AvatarScope {
    pub connection: ConnectionKey,
    pub session: u64,
    pub member: String,
}

impl AvatarScope {
    fn member_matches(&self, members: &[ChannelMember], version: Option<&str>) -> bool {
        members.iter().any(|member| {
            member.id == self.member
                && version.is_none_or(|version| member.avatar_hash.as_deref() == Some(version))
        })
    }

    fn is_current(&self, store: &VoiceStateStore, version: Option<&str>) -> bool {
        let group = if version.is_some() {
            store
                .group_snapshot(&self.connection)
                .map(|reply| reply.group)
        } else {
            store.connection_baseline(&self.connection)
        };
        let Ok(group) = group else { return false };
        if let Some(group) = group {
            return group.is_ready()
                && group.snapshot.session_id.0 == self.session
                && self.member_matches(&group.snapshot.members, version);
        }
        store.snapshot().is_ok_and(|snapshot| {
            snapshot.sync_state == SyncState::Ready
                && snapshot.source == self.connection.source.as_data_source_kind()
                && snapshot.connection_id == Some(DecimalId(self.connection.connection_id.0))
                && snapshot.session_id.0 == self.session
                && self.member_matches(&snapshot.members, version)
        })
    }
}

struct Entry {
    scope: AvatarScope,
    version: String,
    stamp: local::FileStamp,
    digest: [u8; 32],
    png: Vec<u8>,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    pending: HashMap<AvatarScope, u64>,
    bytes: usize,
    generation: u64,
}

impl Cache {
    fn take(&mut self, index: usize) -> Option<Entry> {
        let entry = self.entries.remove(index)?;
        self.bytes -= entry.png.capacity();
        Some(entry)
    }

    fn invalidate(&mut self, scope: &AvatarScope) -> Option<Entry> {
        self.pending.remove(scope);
        let index = self
            .entries
            .iter()
            .position(|entry| entry.scope == *scope)?;
        self.take(index)
    }

    fn insert(&mut self, entry: Entry) {
        self.bytes += entry.png.capacity();
        self.entries.push_back(entry);
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            self.take(0);
        }
    }

    fn lookup(&mut self, version: &str) -> Option<(AvatarScope, String)> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.version == version)?;
        let entry = self.entries.remove(index)?;
        let url = format!("data:image/png;base64,{}", STANDARD.encode(&entry.png));
        let scope = entry.scope.clone();
        self.entries.push_back(entry);
        Some((scope, url))
    }
}

pub(crate) struct AvatarService {
    cache: Mutex<Cache>,
    queued: Arc<Semaphore>,
    workers: Arc<Semaphore>,
    publication: Arc<Mutex<()>>,
    #[cfg(test)]
    ts3_root: Option<std::path::PathBuf>,
}

impl Default for AvatarService {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
            queued: Arc::new(Semaphore::new(32)),
            workers: Arc::new(Semaphore::new(2)),
            publication: Arc::default(),
            #[cfg(test)]
            ts3_root: None,
        }
    }
}

impl AvatarService {
    #[cfg(test)]
    pub(crate) fn with_test_root(ts3_root: std::path::PathBuf) -> Self {
        Self {
            ts3_root: Some(ts3_root),
            ..Self::default()
        }
    }

    // Serializes source lifecycle changes with decoded-version publication.
    pub(crate) fn publication(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.publication)
    }

    pub(crate) fn invalidate(&self, scope: &AvatarScope) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.invalidate(scope);
        }
    }

    pub(crate) fn invalidate_connection(&self, connection: Option<&ConnectionKey>) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        let matches = |scope: &AvatarScope| connection.is_none_or(|key| scope.connection == *key);
        cache.pending.retain(|scope, _| !matches(scope));
        cache.entries.retain(|entry| !matches(&entry.scope));
        cache.bytes = cache.entries.iter().map(|entry| entry.png.capacity()).sum();
    }

    pub(crate) fn has_version(&self, scope: &AvatarScope, version: &str) -> bool {
        self.cache.lock().is_ok_and(|cache| {
            cache
                .entries
                .iter()
                .any(|entry| entry.scope == *scope && entry.version == version)
        })
    }

    pub(crate) fn refresh(
        self: &Arc<Self>,
        store: Arc<VoiceStateStore>,
        scope: AvatarScope,
        relative_hint: String,
    ) -> Option<impl Future<Output = Option<String>> + 'static> {
        if scope.connection.source != ConnectionSource::Ts3 {
            return None;
        }
        local::RelativeHint::parse(&relative_hint)?;
        let pending = Arc::clone(self).reserve(scope)?;
        let service = Arc::clone(self);
        #[cfg(test)]
        let pending_root = service.ts3_root.clone();
        Some(async move {
            service
                .load_hint(pending, store, move || {
                    #[cfg(not(test))]
                    let root = local::ts3_root;
                    #[cfg(test)]
                    let root = || pending_root.clone().or_else(local::ts3_root);
                    let root = root()?;
                    local::read_hint(&root, &local::RelativeHint::parse(&relative_hint)?)
                })
                .await
        })
    }

    fn reserve(self: Arc<Self>, scope: AvatarScope) -> Option<Pending> {
        let mut cache = self.cache.lock().ok()?;
        let previous = cache
            .invalidate(&scope)
            .map(|entry| (entry.stamp, entry.digest, entry.version));
        let slot = Arc::clone(&self.queued).try_acquire_owned().ok()?;
        // The pending map is bounded by the same slots. A newer hint revokes the older one.
        cache.generation = cache.generation.checked_add(1)?;
        let generation = cache.generation;
        cache.pending.insert(scope.clone(), generation);
        drop(cache);
        Some(Pending {
            service: self,
            scope,
            generation,
            previous,
            _slot: slot,
        })
    }

    async fn load_hint(
        self: &Arc<Self>,
        mut pending: Pending,
        store: Arc<VoiceStateStore>,
        read: impl Fn() -> Option<(Vec<u8>, local::FileStamp)> + Send + Sync + 'static,
    ) -> Option<String> {
        let mut result = None;
        let read = Arc::new(read);
        for attempt in 0..2 {
            if attempt != 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if !pending.is_active() || !pending.scope.is_current(&store, None) {
                return None;
            }
            let read = Arc::clone(&read);
            let slot = Arc::clone(&self.workers).acquire_owned().await.ok()?;
            let (returned, output) = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                let output = pending
                    .is_active()
                    .then(|| read())
                    .flatten()
                    .map(|(bytes, stamp)| {
                        let digest: [u8; 32] = Sha256::digest(&bytes).into();
                        let version = pending
                            .previous
                            .take()
                            .filter(|(old_stamp, old_digest, _)| {
                                *old_stamp == stamp && *old_digest == digest
                            })
                            .map_or_else(
                                || format!("av-{:016x}", pending.generation),
                                |(_, _, version)| version,
                            );
                        Some(Entry {
                            scope: pending.scope.clone(),
                            version,
                            digest,
                            stamp,
                            png: decode::thumbnail(&bytes)?,
                        })
                    });
                (pending, output)
            })
            .await
            .ok()?;
            pending = returned;
            if let Some(output) = output {
                result = output;
                break;
            }
        }
        let entry = result?;
        if !pending.scope.is_current(&store, None) {
            return None;
        }
        let mut cache = self.cache.lock().ok()?;
        if cache.pending.get(&pending.scope) != Some(&pending.generation) {
            return None;
        }
        let version = entry.version.clone();
        cache.insert(entry);
        Some(version)
    }
}

struct Pending {
    service: Arc<AvatarService>,
    scope: AvatarScope,
    generation: u64,
    previous: Option<(local::FileStamp, [u8; 32], String)>,
    _slot: OwnedSemaphorePermit,
}

impl Pending {
    fn is_active(&self) -> bool {
        self.service
            .cache
            .lock()
            .is_ok_and(|cache| cache.pending.get(&self.scope) == Some(&self.generation))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut cache) = self.service.cache.lock() {
            if cache.pending.get(&self.scope) == Some(&self.generation) {
                cache.pending.remove(&self.scope);
            }
        }
    }
}

fn require_avatar_reader(label: &str) -> Result<(), String> {
    WindowRole::Main
        .require(label)
        .or_else(|_| WindowRole::OverlayVoice.require(label))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn get_local_avatar(
    window: WebviewWindow,
    service: State<'_, Arc<AvatarService>>,
    store: State<'_, Arc<VoiceStateStore>>,
    avatar_hash: String,
) -> Result<Option<String>, String> {
    require_avatar_reader(window.label())?;
    Ok(lookup_current(&service, &store, &avatar_hash))
}

fn lookup_current(
    service: &AvatarService,
    store: &VoiceStateStore,
    version: &str,
) -> Option<String> {
    let digits = version.strip_prefix("av-")?;
    if digits.len() != 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (scope, url) = service.cache.lock().ok()?.lookup(version)?;
    scope.is_current(store, Some(version)).then_some(url)
}
