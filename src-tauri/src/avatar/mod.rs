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

type PreviousAvatar = (local::FileStamp, [u8; 32], String);

struct Refresh {
    generation: u64,
    previous: Option<PreviousAvatar>,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    pending: HashMap<AvatarScope, Refresh>,
    bytes: usize,
    generation: u64,
}

impl Cache {
    fn active(&self, pending: &Pending) -> bool {
        self.pending
            .get(&pending.scope)
            .is_some_and(|refresh| refresh.generation == pending.generation)
    }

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
    test_root: Option<std::path::PathBuf>,
}

impl Default for AvatarService {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
            queued: Arc::new(Semaphore::new(32)),
            workers: Arc::new(Semaphore::new(2)),
            publication: Arc::default(),
            #[cfg(test)]
            test_root: None,
        }
    }
}

impl AvatarService {
    #[cfg(test)]
    pub(crate) fn with_test_root(test_root: std::path::PathBuf) -> Self {
        Self {
            test_root: Some(test_root),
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
        // Trust the current baseline, never an identity assertion in a hint.
        let is_self = relative_hint.len() == 56
            && store
                .connection_baseline(&scope.connection)
                .ok()
                .flatten()
                .is_some_and(|group| {
                    group.is_ready()
                        && group.snapshot.session_id.0 == scope.session
                        && group
                            .snapshot
                            .members
                            .iter()
                            .any(|m| m.id == scope.member && m.is_self)
                });
        local::RelativeHint::parse(&relative_hint, is_self)?;
        let pending = Arc::clone(self).reserve(scope)?;
        let service = Arc::clone(self);
        #[cfg(test)]
        let pending_root = service.test_root.clone();
        Some(async move {
            service
                .load_hint(pending, store, move || {
                    #[cfg(not(test))]
                    let root = local::ts3_root;
                    #[cfg(test)]
                    let root = || pending_root.clone().or_else(local::ts3_root);
                    let root = root()?;
                    local::read_hint(&root, &local::RelativeHint::parse(&relative_hint, is_self)?)
                })
                .await
        })
    }

    fn reserve(self: Arc<Self>, scope: AvatarScope) -> Option<Pending> {
        let mut cache = self.cache.lock().ok()?;
        // A second notification can arrive while the first is waiting for the file.
        let superseded = cache.pending.remove(&scope);
        let previous = cache
            .invalidate(&scope)
            .map(|entry| (entry.stamp, entry.digest, entry.version))
            .or_else(|| superseded?.previous);
        let slot = Arc::clone(&self.queued).try_acquire_owned().ok()?;
        // The pending map is bounded by the same slots. A newer hint revokes the older one.
        cache.generation = cache.generation.checked_add(1)?;
        let generation = cache.generation;
        cache.pending.insert(
            scope.clone(),
            Refresh {
                generation,
                previous: previous.clone(),
            },
        );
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
        const DELAYS: [u64; 5] = [0, 150, 350, 800, 1500];
        for (attempt, delay) in DELAYS.into_iter().enumerate() {
            if delay != 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            if !pending.is_active() || !pending.scope.is_current(&store, None) {
                return None;
            }
            let read = Arc::clone(&read);
            let slot = Arc::clone(&self.workers).acquire_owned().await.ok()?;
            let (returned, output) = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                let output =
                    pending
                        .is_active()
                        .then(|| read())
                        .flatten()
                        .and_then(|(bytes, stamp)| {
                            let digest: [u8; 32] = Sha256::digest(&bytes).into();
                            // A flag event can precede replacement of the same cache file.
                            if attempt + 1 < DELAYS.len()
                                && pending
                                    .previous
                                    .as_ref()
                                    .is_some_and(|(_, old, _)| *old == digest)
                            {
                                return None;
                            }
                            let png = decode::thumbnail(&bytes)?;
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
                                png,
                            })
                        });
                (pending, output)
            })
            .await
            .ok()?;
            pending = returned;
            if output.is_some() {
                result = output;
                break;
            }
        }
        let entry = result?;
        if !pending.scope.is_current(&store, None) {
            return None;
        }
        let mut cache = self.cache.lock().ok()?;
        if !cache.active(&pending) {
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
    previous: Option<PreviousAvatar>,
    _slot: OwnedSemaphorePermit,
}

impl Pending {
    fn is_active(&self) -> bool {
        self.service
            .cache
            .lock()
            .is_ok_and(|cache| cache.active(self))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut cache) = self.service.cache.lock() {
            if cache.active(self) {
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
pub(crate) async fn get_local_avatar(
    window: WebviewWindow,
    service: State<'_, Arc<AvatarService>>,
    store: State<'_, Arc<VoiceStateStore>>,
    avatar_hash: String,
) -> Result<Option<String>, String> {
    require_avatar_reader(window.label())?;
    if let Some(checksum) = ts6_checksum(&avatar_hash) {
        return Ok(service.resolve_ts6(&store, avatar_hash, checksum).await);
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Checksum([u8; 16]);
impl std::fmt::Debug for Checksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
impl Checksum {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if raw.len() != 32 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut bytes = [0; 16];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(bytes))
    }
}

// Only live TS6 client states own these opaque handles. Reserve the high bit
// to keep them separate from the TS3 service's sequential versions.
static TS6_HINTS: std::sync::LazyLock<Mutex<HashMap<String, Checksum>>> =
    std::sync::LazyLock::new(Mutex::default);
#[derive(Debug)]
pub(crate) struct Ts6Avatar {
    pub(crate) version: String,
    checksum: Checksum,
}
impl Ts6Avatar {
    pub(crate) fn update(slot: &mut Option<Arc<Self>>, value: Option<Checksum>) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
        if slot.as_ref().map(|a| a.checksum) == value {
            return;
        }
        *slot = value.and_then(|checksum| {
            let version = format!("av-{:016x}", NEXT.fetch_add(1, Ordering::Relaxed));
            TS6_HINTS.lock().ok()?.insert(version.clone(), checksum);
            Some(Arc::new(Self { version, checksum }))
        });
    }
}
impl Drop for Ts6Avatar {
    fn drop(&mut self) {
        if let Ok(mut hints) = TS6_HINTS.lock() {
            hints.remove(&self.version);
        }
    }
}
fn ts6_checksum(version: &str) -> Option<Checksum> {
    TS6_HINTS.lock().ok()?.get(version).copied()
}

fn ts6_scope(store: &VoiceStateStore, version: &str) -> Option<AvatarScope> {
    let find = |snapshot: &crate::domain::VoiceSnapshot| {
        if snapshot.sync_state != SyncState::Ready
            || snapshot.source != crate::domain::DataSourceKind::Ts6
        {
            return None;
        }
        let member = snapshot
            .members
            .iter()
            .find(|m| m.avatar_hash.as_deref() == Some(version))?;
        Some(AvatarScope {
            connection: ConnectionKey::new(ConnectionSource::Ts6, snapshot.connection_id?.0)?,
            session: snapshot.session_id.0,
            member: member.id.clone(),
        })
    };
    store
        .collection_snapshot()
        .ok()?
        .groups
        .iter()
        .find_map(|g| {
            if !g.is_ready() || g.key.source != ConnectionSource::Ts6 {
                return None;
            }
            let member = g
                .snapshot
                .members
                .iter()
                .find(|m| m.avatar_hash.as_deref() == Some(version))?;
            Some(AvatarScope {
                connection: g.key.clone(),
                session: g.snapshot.session_id.0,
                member: member.id.clone(),
            })
        })
        .or_else(|| find(&store.snapshot().ok()?))
}

impl AvatarService {
    async fn resolve_ts6(
        &self,
        store: &VoiceStateStore,
        version: String,
        checksum: Checksum,
    ) -> Option<String> {
        let scope = ts6_scope(store, &version)?;
        if !scope.is_current(store, Some(&version)) {
            return None;
        }
        if let Some(url) = lookup_current(self, store, &version) {
            return Some(url);
        }
        let _queue = self.queued.try_acquire().ok()?;
        for delay in [0, 250, 1000, 3000] {
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let permit = self.workers.clone().acquire_owned().await.ok()?;
            if !scope.is_current(store, Some(&version)) {
                return None;
            }
            #[cfg(test)]
            let root = self.test_root.clone();
            let result = tokio::task::spawn_blocking(move || {
                #[cfg(not(test))]
                let root = local::ts6_root();
                let _permit = permit;
                let (bytes, stamp) = local::read_ts6(&root?, checksum)?;
                Some((
                    decode::thumbnail(&bytes)?,
                    stamp,
                    Sha256::digest(&bytes).into(),
                ))
            })
            .await
            .ok()?;
            if let Some((png, stamp, digest)) = result {
                if ts6_checksum(&version) != Some(checksum)
                    || !scope.is_current(store, Some(&version))
                {
                    return None;
                }
                let mut cache = self.cache.lock().ok()?;
                cache.invalidate(&scope);
                cache.insert(Entry {
                    scope,
                    version: version.clone(),
                    png,
                    stamp,
                    digest,
                });
                drop(cache);
                return lookup_current(self, store, &version);
            }
        }
        None
    }
}
