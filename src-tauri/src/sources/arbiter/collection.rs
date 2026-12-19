use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::domain::{ConnectionKey, ConnectionSource, DataSourceMode, MicEvidence};
use crate::voice::CollectionProjection;

use super::{PreferredSource, ACTIVE_SOURCE_HOLD_MS, SELF_TALK_WINDOW_MS};

pub(crate) struct Candidate<'a> {
    pub key: &'a ConnectionKey,
    pub mic: MicEvidence,
    pub last_talk: Option<u64>,
    pub ready: bool,
    pub hidden: bool,
    pub placeholder_until: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProjectionChange {
    Passive,
    Explicit,
    Placeholder,
}

#[derive(Default)]
pub(crate) struct CollectionArbiter {
    admitted_at: BTreeMap<ConnectionKey, u64>,
    current: BTreeMap<ConnectionSource, ConnectionKey>,
    real_active: Option<(ConnectionSource, u64)>,
    deadline: Option<u64>,
}

impl CollectionArbiter {
    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    pub fn set_current(&mut self, key: ConnectionKey) {
        self.current.insert(key.source, key);
    }

    pub fn clear_current(&mut self, source: ConnectionSource) {
        self.current.remove(&source);
    }

    fn wake_at(&mut self, deadline: u64, now: u64) {
        if deadline > now {
            self.deadline = Some(self.deadline.map_or(deadline, |old| old.min(deadline)));
        }
    }

    pub fn select(
        &mut self,
        previous: Option<&CollectionProjection>,
        mut next: CollectionProjection,
        preferred: PreferredSource,
        candidates: &[Candidate<'_>],
        now: u64,
        change: ProjectionChange,
    ) -> CollectionProjection {
        self.deadline = None;
        self.current
            .retain(|_, key| candidates.iter().any(|connection| connection.key == key));
        let epoch_changed = previous.is_none_or(|old| {
            old.mode != next.mode
                || old.mock_enabled != next.mock_enabled
                || old.layout.multi_server.enabled != next.layout.multi_server.enabled
        });
        if epoch_changed {
            self.admitted_at.clear();
        }
        let eligible = |candidate: &&Candidate<'_>| match (next.mock_enabled, next.mode) {
            (true, _) => candidate.key.source == ConnectionSource::Mock,
            (false, DataSourceMode::Auto) => candidate.key.source != ConnectionSource::Mock,
            (false, DataSourceMode::Ts6) => candidate.key.source == ConnectionSource::Ts6,
            (false, DataSourceMode::Ts3) => candidate.key.source == ConnectionSource::Ts3,
        };
        let mut ready: Vec<_> = candidates
            .iter()
            .filter(|candidate| candidate.ready && !candidate.hidden)
            .filter(eligible)
            .collect();
        let explicit = change == ProjectionChange::Explicit;
        if !next.layout.multi_server.enabled {
            next.keys = self.select_single(&next, preferred, &ready, now);
            return next;
        }

        // Display order starts with retained admissions. Rank is used only to
        // select a victim or open slot and to sample height priority on commit.
        ready.sort_by_key(|candidate| {
            (
                candidate.mic,
                Reverse(recent(candidate.last_talk, now)),
                candidate.key.connection_id,
            )
        });
        let placeholders: BTreeMap<_, _> = candidates
            .iter()
            .filter(|candidate| {
                !epoch_changed
                    && !candidate.hidden
                    && candidate.placeholder_until.is_some_and(|until| until > now)
                    && (next.mock_enabled || next.mode == DataSourceMode::Auto || !ready.is_empty())
            })
            .filter(eligible)
            .map(|candidate| {
                (
                    candidate.key,
                    candidate.placeholder_until.expect("live placeholder"),
                )
            })
            .collect();
        let ranks: BTreeMap<_, _> = ready
            .iter()
            .enumerate()
            .map(|(rank, candidate)| (candidate.key, rank))
            .collect();
        let rank = |key: &ConnectionKey| ranks.get(key).copied();
        let limit = usize::from(next.layout.multi_server.max_visible_servers);
        let mut keys = previous
            .filter(|_| !epoch_changed)
            .map_or_else(Vec::new, |old| {
                old.keys
                    .iter()
                    .filter(|key| rank(key).is_some() || placeholders.contains_key(key))
                    .cloned()
                    .collect()
            });
        if keys.len() > limit {
            // Explicit budget reductions use the same alive-before-placeholder priority.
            let mut keep = keys.clone();
            keep.sort_by_key(|key| (rank(key).is_none(), rank(key), key.connection_id));
            keep.truncate(limit);
            keys.retain(|key| keep.contains(key));
        }
        let bypass_hold = explicit || epoch_changed;
        for (index, candidate) in ready.iter().enumerate() {
            if keys.contains(candidate.key) {
                continue;
            }
            if keys.len() < limit {
                keys.push(candidate.key.clone());
                continue;
            }
            if change == ProjectionChange::Placeholder {
                break;
            }
            // An admission from this pass has a better rank than subsequent candidates.
            let mut victim = None;
            for (slot, key) in keys.iter().enumerate() {
                let Some(old_rank) = rank(key).filter(|old_rank| *old_rank > index) else {
                    continue;
                };
                let held_until = self
                    .admitted_at
                    .get(key)
                    .copied()
                    .unwrap_or(now)
                    .saturating_add(ACTIVE_SOURCE_HOLD_MS);
                if !bypass_hold && held_until > now {
                    self.wake_at(held_until, now);
                } else if victim.is_none_or(|(_, worst)| old_rank > worst) {
                    victim = Some((slot, old_rank));
                }
            }
            if let Some((slot, _)) = victim {
                keys.remove(slot);
                keys.push(candidate.key.clone());
            }
        }
        self.admitted_at.retain(|key, _| keys.contains(key));
        for key in &keys {
            self.admitted_at.entry(key.clone()).or_insert(now);
            if let Some(&until) = placeholders.get(key) {
                self.wake_at(until, now);
            }
        }
        for candidate in &ready {
            if let Some(talk) = recent(candidate.last_talk, now) {
                self.wake_at(talk.saturating_add(SELF_TALK_WINDOW_MS + 1), now);
            }
        }
        next.layout.overflow_server_count = u32::try_from(
            ready
                .iter()
                .filter(|candidate| !keys.contains(candidate.key))
                .count(),
        )
        .unwrap_or(u32::MAX);
        next.layout.height_priority_keys = keys.clone();
        next.layout
            .height_priority_keys
            .sort_by_key(|key| (rank(key).is_none(), rank(key), key.connection_id));

        // Pure evidence changes do not publish a new height ordering.
        if let Some(old) = previous.filter(|_| !epoch_changed) {
            let proposed_priority = std::mem::take(&mut next.layout.height_priority_keys);
            next.layout
                .height_priority_keys
                .clone_from(&old.layout.height_priority_keys);
            if old.keys != keys
                || old.layout != next.layout
                || change == ProjectionChange::Placeholder
            {
                next.layout.height_priority_keys = proposed_priority;
            }
        }
        next.keys = keys;
        next
    }

    fn select_single(
        &mut self,
        view: &CollectionProjection,
        preferred: PreferredSource,
        ready: &[&Candidate<'_>],
        now: u64,
    ) -> Vec<ConnectionKey> {
        let choose = |source| {
            ready
                .iter()
                .filter(|entry| entry.key.source == source)
                .min_by_key(|entry| {
                    (
                        self.current.get(&source) != Some(entry.key),
                        entry.key.connection_id,
                    )
                })
                .copied()
        };
        let selected = if view.mock_enabled {
            choose(ConnectionSource::Mock)
        } else {
            let previous = self.real_active;
            let ts6 = choose(ConnectionSource::Ts6);
            let ts3 = choose(ConnectionSource::Ts3);
            let selected = match (ts6, ts3) {
                (Some(a), Some(b)) => {
                    let talk = |source| {
                        ready
                            .iter()
                            .filter(|entry| entry.key.source == source)
                            .filter_map(|entry| recent(entry.last_talk, now))
                            .max()
                    };
                    let a_talk = talk(ConnectionSource::Ts6);
                    let b_talk = talk(ConnectionSource::Ts3);
                    for stamp in [a_talk, b_talk].into_iter().flatten() {
                        self.wake_at(stamp.saturating_add(SELF_TALK_WINDOW_MS + 1), now);
                    }
                    let held = previous
                        .filter(|(_, since)| now.saturating_sub(*since) < ACTIVE_SOURCE_HOLD_MS);
                    if a_talk != b_talk {
                        Some(if a_talk > b_talk { a } else { b })
                    } else if let Some((source, since)) = held {
                        self.wake_at(since.saturating_add(ACTIVE_SOURCE_HOLD_MS), now);
                        Some(if source == ConnectionSource::Ts6 {
                            a
                        } else {
                            b
                        })
                    } else {
                        Some(if preferred == PreferredSource::Ts6 {
                            a
                        } else {
                            b
                        })
                    }
                }
                (a, b) => a.or(b),
            };
            self.real_active = selected.map(|entry| {
                previous
                    .filter(|(source, _)| *source == entry.key.source)
                    .unwrap_or((entry.key.source, now))
            });
            selected
        };
        selected
            .into_iter()
            .map(|entry| entry.key.clone())
            .collect()
    }
}

fn recent(talk: Option<u64>, now: u64) -> Option<u64> {
    talk.filter(|time| {
        now.checked_sub(*time)
            .is_some_and(|age| age <= SELF_TALK_WINDOW_MS)
    })
}
