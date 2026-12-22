//! The selected game's snapshots as the window last listed them, and what the
//! window works out from them once rather than every frame.
//!
//! [`SnapshotList`] can be read like a `Vec`, but changed only through its
//! own methods, and each change gives it a new [`generation`]. What is worked
//! out from the list is keyed on that generation (the snapshot table's rows,
//! see [`super::snapshot_table::RowCache`]) or kept inside the list and
//! dropped on every change (the location summary), so a change can't leave a
//! stale copy behind.
//!
//! [`generation`]: SnapshotList::generation

use savecore::{
    locations,
    types::{LocationInfo, SnapshotSummary},
};
use std::{
    cell::OnceCell,
    ops::Deref,
    sync::atomic::{AtomicU64, Ordering},
};

/// Hands out generations. One counter for every list, so that no two
/// versions of any list, even one built afresh, share a generation.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// A game's snapshots. Derefs to the `Vec` for reading; there is no mutable
/// deref, so every change goes through a method that takes a new generation.
#[derive(Debug, Clone)]
pub(super) struct SnapshotList {
    snapshots: Vec<SnapshotSummary>,
    generation: u64,
    /// [`locations::summarize`] of `snapshots`, worked out when first asked.
    locations: OnceCell<Vec<LocationInfo>>,
}

impl Default for SnapshotList {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl From<Vec<SnapshotSummary>> for SnapshotList {
    fn from(snapshots: Vec<SnapshotSummary>) -> Self {
        Self {
            snapshots,
            generation: next_generation(),
            locations: OnceCell::new(),
        }
    }
}

impl Deref for SnapshotList {
    type Target = Vec<SnapshotSummary>;

    fn deref(&self) -> &Self::Target {
        &self.snapshots
    }
}

impl<'a> IntoIterator for &'a SnapshotList {
    type Item = &'a SnapshotSummary;
    type IntoIter = std::slice::Iter<'a, SnapshotSummary>;

    fn into_iter(self) -> Self::IntoIter {
        self.snapshots.iter()
    }
}

impl SnapshotList {
    /// Changes whenever the snapshots do. Two lists with the same generation
    /// hold the same snapshots.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Every snapshot, to change some of them. Counts as a change whether or
    /// not anything is changed.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, SnapshotSummary> {
        self.changed();
        self.snapshots.iter_mut()
    }

    pub fn clear(&mut self) {
        self.changed();
        self.snapshots.clear();
    }

    /// The locations in use and their counts, grouped as the core groups
    /// them (see [`locations::summarize`]).
    pub fn locations(&self) -> &[LocationInfo] {
        self.locations
            .get_or_init(|| locations::summarize(&self.snapshots))
    }

    fn changed(&mut self) {
        self.generation = next_generation();
        self.locations = OnceCell::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use savecore::{snapshot::SnapshotKind, types::SnapshotIntegrity};

    fn summary(id: &str, location: Option<&str>) -> SnapshotSummary {
        SnapshotSummary {
            id: format!("ds3/{id}"),
            dir: String::new(),
            game_slug: "ds3".into(),
            created_at: None,
            kind: Some(SnapshotKind::Quick),
            label: None,
            folder: None,
            location: location.map(str::to_owned),
            attempts: 0,
            steam_id64: None,
            file_count: None,
            archive_size: None,
            integrity: SnapshotIntegrity::Unchecked,
            warnings: Vec::new(),
        }
    }

    fn counts(list: &SnapshotList) -> Vec<(String, usize)> {
        list.locations()
            .iter()
            .map(|info| (info.name.clone(), info.snapshot_count))
            .collect()
    }

    #[test]
    fn every_change_takes_a_new_generation() {
        let mut list = SnapshotList::from(vec![summary("20260101T000000.000Z", None)]);
        let mut seen = vec![list.generation()];
        list.iter_mut().for_each(|snapshot| snapshot.attempts += 1);
        seen.push(list.generation());
        list.clear();
        seen.push(list.generation());
        list = vec![summary("20260102T000000.000Z", None)].into();
        seen.push(list.generation());
        // A list built afresh never reuses an earlier generation.
        seen.push(SnapshotList::default().generation());
        let mut unique = seen.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), seen.len(), "{seen:?}");

        // Reading doesn't change it.
        let before = list.generation();
        let _ = (list.len(), list.iter().count(), list.locations());
        assert_eq!(list.generation(), before);
    }

    #[test]
    fn the_location_summary_follows_every_change() {
        let mut list = SnapshotList::from(vec![
            summary("20260101T000000.000Z", Some("Stormhill")),
            summary("20260102T000000.000Z", Some("stormhill ")),
            summary("20260103T000000.000Z", None),
        ]);
        assert_eq!(counts(&list), [("Stormhill".to_owned(), 2)]);

        // Setting a location, as the Set location dialog does at once.
        if let Some(snapshot) = list.iter_mut().find(|s| s.location.is_none()) {
            snapshot.location = Some("Limgrave".into());
        }
        assert_eq!(
            counts(&list),
            [("Stormhill".to_owned(), 2), ("Limgrave".to_owned(), 1)]
        );

        // A reload, say after a snapshot went to the Trash.
        list = vec![summary("20260103T000000.000Z", Some("Limgrave"))].into();
        assert_eq!(counts(&list), [("Limgrave".to_owned(), 1)]);

        list.clear();
        assert!(counts(&list).is_empty());
    }
}
