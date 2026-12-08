//! The [`SnapshotId`]: the name of a snapshot in the backup root.

use anyhow::bail;
use serde::{Serialize, Serializer};
use std::{fmt, str::FromStr};

/// The name of a snapshot in the backup root, written `<game>/<name>`.
///
/// It stays the same while the snapshot is in the trash, and the store never
/// gives two snapshots of a game the same one. Names are zero-padded
/// timestamps with an optional `-NN` suffix, so within a game the order of
/// IDs is creation order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SnapshotId {
    game: String,
    name: String,
}

impl SnapshotId {
    /// Checks both parts: neither is empty or starts with a dot, and neither
    /// contains `/` or `\`, so an ID never leaves its game's directory.
    pub fn new(game: &str, name: &str) -> anyhow::Result<Self> {
        let valid =
            |part: &str| !part.is_empty() && !part.starts_with('.') && !part.contains(['/', '\\']);
        if !valid(game) || !valid(name) {
            bail!("{game}/{name} is not a snapshot ID (<game>/<timestamp>)");
        }
        Ok(Self {
            game: game.to_string(),
            name: name.to_string(),
        })
    }

    /// Parses `<game>/<name>`.
    pub fn parse(id: &str) -> anyhow::Result<Self> {
        match id.split_once('/') {
            Some((game, name)) => Self::new(game, name)
                .map_err(|_| anyhow::anyhow!("{id} is not a snapshot ID (<game>/<timestamp>)")),
            None => bail!("{id} is not a snapshot ID (<game>/<timestamp>)"),
        }
    }

    pub fn game(&self) -> &str {
        &self.game
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for SnapshotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.game, self.name)
    }
}

impl FromStr for SnapshotId {
    type Err = anyhow::Error;

    fn from_str(id: &str) -> anyhow::Result<Self> {
        Self::parse(id)
    }
}

impl Serialize for SnapshotId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl PartialEq<str> for SnapshotId {
    fn eq(&self, other: &str) -> bool {
        other
            .split_once('/')
            .is_some_and(|(game, name)| game == self.game && name == self.name)
    }
}

impl PartialEq<String> for SnapshotId {
    fn eq(&self, other: &String) -> bool {
        self == other.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_parse_into_game_and_name_and_display_back() {
        let id = SnapshotId::parse("ds3/20261128T101500.123Z").unwrap();
        assert_eq!(id.game(), "ds3");
        assert_eq!(id.name(), "20261128T101500.123Z");
        assert_eq!(id.to_string(), "ds3/20261128T101500.123Z");
        assert_eq!(
            serde_json::to_value(&id).unwrap(),
            "ds3/20261128T101500.123Z"
        );
    }

    #[test]
    fn ids_that_could_leave_the_game_directory_are_refused() {
        for bad in [
            "",
            "ds3",
            "ds3/",
            "/snap",
            "ds3/.trash",
            ".trash/snap",
            "ds3/../x",
            "ds3/a/b",
            "ds3/a\\b",
            "a\\..\\../snap",
            "/elsewhere/snap",
        ] {
            assert!(SnapshotId::parse(bad).is_err(), "{bad:?} parsed");
        }
    }

    #[test]
    fn ids_order_by_game_then_name() {
        let mut ids = [
            "ds3/20000101T000000.000Z-01",
            "er/1",
            "ds3/20000101T000000.000Z",
        ]
        .map(|id| SnapshotId::parse(id).unwrap());
        ids.sort();
        assert_eq!(
            ids.map(|id| id.to_string()),
            [
                "ds3/20000101T000000.000Z",
                "ds3/20000101T000000.000Z-01",
                "er/1"
            ]
        );
    }
}
