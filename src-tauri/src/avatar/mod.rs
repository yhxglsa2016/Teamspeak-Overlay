mod decode;
mod local;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, VecDeque},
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
        let Ok(reply) = store.group_snapshot(&self.connection) else {
            return false;
        };
        if let Some(group) = reply.group {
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
}

impl Default for AvatarService {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
            queued: Arc::new(Semaphore::new(32)),
            workers: Arc::new(Semaphore::new(2)),
        }
    }
}

// The legacy Bridge does not provide trusted hints. Only a future authenticated
// producer may call this boundary, and must invalidate on member lifecycle changes.
#[allow(dead_code)]
impl AvatarService {
    pub(crate) fn invalidate(&self, scope: &AvatarScope) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.invalidate(scope);
        }
    }

    pub(crate) async fn refresh(
        self: &Arc<Self>,
        store: Arc<VoiceStateStore>,
        scope: AvatarScope,
        relative_hint: String,
    ) -> Option<String> {
        if scope.connection.source != ConnectionSource::Ts3 || !scope.is_current(&store, None) {
            return None;
        }
        let permit = Arc::clone(self).reserve(scope)?;
        local::RelativeHint::parse(&relative_hint)?;
        let root_and_file = move || {
            let root = local::ts3_root()?;
            local::read_hint(&root, &local::RelativeHint::parse(&relative_hint)?)
        };
        self.load_hint(permit, store, root_and_file).await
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
