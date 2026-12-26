//! Elden Ring place names by place ID (the u32 at `+0x32` of a profile
//! summary), from the game's own data. `scripts/elden-ring-graces.py`
//! generates the table.
//!
//! A place ID is one of the game's area names: the English PlaceName text
//! from 10000 to 99999, such as 10000 "Stormveil Castle", 30020 "Stormfoot
//! Catacombs" or 63000 "Altus Plateau". A save records the area the
//! character is in, not the last grace's: real saves read 10010 "Chapel of
//! Anticipation", which has no grace.
//!
//! Each row is a place ID, a map it's read in, and the place's name. A
//! place is read in:
//!
//! - its own map, for a place in a numbered map (a legacy dungeon, the
//!   underground, a catacomb, cave or tunnel, a DLC area): `AABBc` is in
//!   `mAA_BB`, so 30020 is in `m30_02`. The graces bear this out: every
//!   such place with graces filed under it has one in its own map.
//! - the map of each grace filed under it. BonfireWarpParam's
//!   `bonfireSubCategoryId` puts each grace in a group of the map menu, and
//!   BonfireWarpSubCategoryParam names the group after an area. Most groups
//!   have the area's ID; the DLC's open-world groups are matched by name
//!   (6800 is "Gravesite Plain", area 68000). A grace in a numbered map gives
//!   exactly that map. One in the open world gives any tile of it: `m60`, or
//!   `m61` in the DLC.
//!
//! So an open-world region is read anywhere in its open world, and in the
//! dungeons whose graces the menu lists under it. An unknown ID, or a known
//! ID read in a map that isn't its own (a mod, or a game update that moved
//! things), gives no name rather than a wrong one. The tests check the table
//! against place IDs read from real saves.
//!
//! Nothing here is copied from another save tool.

mod table;

use super::MapId;
use Map::{Block, OpenWorld};
use table::PLACES;

/// A map a place ID is read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Map {
    /// Exactly the map `mAA_BB`.
    Block(u8, u8),
    /// Any tile of the open world `mAA`: 60 in the base game, 61 in the DLC.
    OpenWorld(u8),
}

impl Map {
    fn fits(self, map_id: MapId) -> bool {
        match self {
            Block(area, block) => map_id.area() == area && map_id.block() == block,
            OpenWorld(area) => map_id.area() == area,
        }
    }
}

/// The name of place `id`, read in map `map_id`. `None` when the table
/// doesn't know the ID, or the map isn't one of the place's (a modded game,
/// or a game update that changed the IDs).
pub fn name(id: u32, map_id: MapId) -> Option<&'static str> {
    PLACES
        .iter()
        .find(|(place, map, _)| *place == id && map.fits(map_id))
        .map(|(_, _, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(area: u8, block: u8, x: u8, y: u8) -> MapId {
        MapId([y, x, block, area])
    }

    /// Place IDs and maps read from real saves: the fixtures in
    /// `savecore/testdata/elden-ring` and other saves of the owner's.
    #[test]
    fn names_what_real_saves_record() {
        let seen = [
            (10000, map(10, 0, 0, 0), "Stormveil Castle"),
            (10010, map(10, 1, 0, 0), "Chapel of Anticipation"),
            (11100, map(11, 10, 0, 0), "Roundtable Hold"),
            (13000, map(13, 0, 0, 0), "Crumbling Farum Azula"),
            (21010, map(21, 1, 0, 0), "Specimen Storehouse"),
            (61000, map(60, 42, 36, 0), "Limgrave"),
            (61000, map(60, 43, 37, 0), "Limgrave"),
            (61000, map(60, 44, 36, 0), "Limgrave"),
            (63000, map(60, 39, 51, 0), "Altus Plateau"),
            (63000, map(60, 40, 53, 0), "Altus Plateau"),
            (63002, map(60, 43, 53, 0), "Capital Outskirts"),
            (65001, map(60, 52, 53, 0), "Flame Peak"),
        ];
        for (id, map_id, expected) in seen {
            assert_eq!(name(id, map_id), Some(expected), "{id} in {map_id:?}");
        }
    }

    #[test]
    fn a_place_needs_its_own_map() {
        assert_eq!(name(30020, map(30, 2, 0, 0)), Some("Stormfoot Catacombs"));
        assert_eq!(name(12020, map(12, 7, 0, 0)), Some("Nokron, Eternal City"));
        assert_eq!(name(68000, map(61, 47, 40, 0)), Some("Gravesite Plain"));
        // A region is also read in a dungeon whose grace the menu lists
        // under it: Stormfoot Catacombs' grace is under Limgrave.
        assert_eq!(name(61000, map(30, 2, 0, 0)), Some("Limgrave"));
        // Right ID, wrong map: a mod or an update moved things.
        assert_eq!(name(10000, map(60, 42, 36, 0)), None);
        assert_eq!(name(30020, map(30, 3, 0, 0)), None);
        assert_eq!(name(61000, map(10, 0, 0, 0)), None);
        assert_eq!(name(61000, map(61, 45, 40, 0)), None);
        assert_eq!(name(68000, map(60, 47, 40, 0)), None);
        // Not area names: a grace's name, a DLC map-menu group, nothing.
        assert_eq!(name(610007, map(60, 43, 37, 0)), None);
        assert_eq!(name(6800, map(61, 47, 40, 0)), None);
        assert_eq!(name(0, map(0, 0, 0, 0)), None);
    }
}
