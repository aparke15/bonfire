//! Our own table from Elden Ring place-name IDs (the u32 at `+0x32` of a
//! profile summary) to the place's name.
//!
//! # How this table was made
//!
//! It is written by hand for Bonfire. No table from another save tool was
//! copied (er-save-manager's licence forbids redistribution, and other
//! tools state no licence). The names are the game's own names for its
//! places, as the player sees them.
//!
//! Each row has an ID, the map it must be read with, and a name:
//!
//! - **Confirmed** rows come from real saves (issue #56,
//!   `savecore/testdata/elden-ring`): the save's place ID and map ID were
//!   read from the profile summary, and the owner said where the character
//!   really stood.
//! - **Inferred** rows follow the rule those saves show: in a legacy dungeon
//!   or DLC area the place ID repeats the map number, `mAA_BB` → `AABB0`
//!   (`m10_00` → 10000, `m11_10` → 11100, `m21_01` → 21010). They are only
//!   for maps whose place is well known. Because a row only matches with its
//!   own map, an inferred row can't name the wrong place: if the game uses
//!   another ID there, the result is no name.
//!
//! Open-world IDs are regions, not map tiles (61000 is all of Limgrave), so
//! they are only listed once seen in a real save. IDs we haven't confirmed,
//! such as 63000 (probably Altus Plateau), are left out: an unknown ID gives
//! no location rather than a guess.
//!
//! To add a row: stand somewhere in the game, save, read the character's
//! place ID and map ID from the profile summary (see [`super::Slot`]), and
//! add the row with the place's name under **Confirmed**.

use super::MapId;

/// The map a place ID must be read with.
#[derive(Debug, Clone, Copy)]
enum Map {
    /// Exactly the map `mAA_BB`.
    Block(u8, u8),
    /// Any tile of the open world `mAA` (60: the base game).
    OpenWorld(u8),
}

impl Map {
    fn fits(self, map_id: MapId) -> bool {
        match self {
            Map::Block(area, block) => map_id.area() == area && map_id.block() == block,
            Map::OpenWorld(area) => map_id.area() == area,
        }
    }
}

/// `(place ID, map, name)`.
const PLACES: &[(u32, Map, &str)] = &[
    // Confirmed on real saves (#56).
    (10000, Map::Block(10, 0), "Stormveil Castle"),
    (11100, Map::Block(11, 10), "Roundtable Hold"),
    (13000, Map::Block(13, 0), "Crumbling Farum Azula"),
    (
        21010,
        Map::Block(21, 1),
        "Specimen Storehouse (Shadow Keep)",
    ),
    (61000, Map::OpenWorld(60), "Limgrave"),
    (63002, Map::OpenWorld(60), "Capital Outskirts"),
    (
        65001,
        Map::OpenWorld(60),
        "Flame Peak (Mountaintops of the Giants)",
    ),
    // Inferred from the map number (see the module docs); still to be
    // confirmed on a real save.
    (10010, Map::Block(10, 1), "Chapel of Anticipation"),
    (11000, Map::Block(11, 0), "Leyndell, Royal Capital"),
    (11050, Map::Block(11, 5), "Leyndell, Ashen Capital"),
    (14000, Map::Block(14, 0), "Academy of Raya Lucaria"),
    (15000, Map::Block(15, 0), "Miquella's Haligtree"),
    (16000, Map::Block(16, 0), "Volcano Manor"),
    (18000, Map::Block(18, 0), "Stranded Graveyard"),
    (20000, Map::Block(20, 0), "Belurat, Tower Settlement"),
    (20010, Map::Block(20, 1), "Enir-Ilim"),
    (21000, Map::Block(21, 0), "Shadow Keep"),
    (35000, Map::Block(35, 0), "Subterranean Shunning-Grounds"),
];

/// The name of place `id`, read with map `map_id`. `None` when the table
/// doesn't know the ID, or the map doesn't fit it (a modded game, or a game
/// update that changed the IDs).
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

    #[test]
    fn ids_are_unique() {
        for (index, (id, ..)) in PLACES.iter().enumerate() {
            assert!(
                PLACES[index + 1..].iter().all(|(other, ..)| other != id),
                "{id} is listed twice"
            );
        }
    }

    #[test]
    fn inferred_rows_repeat_their_map_number() {
        for (id, map, _) in PLACES {
            if let Map::Block(area, block) = map {
                assert_eq!(*id / 10, u32::from(*area) * 100 + u32::from(*block), "{id}");
            }
        }
    }

    #[test]
    fn a_place_needs_its_own_map() {
        assert_eq!(name(10000, map(10, 0, 0, 0)), Some("Stormveil Castle"));
        assert_eq!(name(61000, map(60, 42, 36, 0)), Some("Limgrave"));
        // Right ID, wrong map: a mod or an update moved things.
        assert_eq!(name(10000, map(60, 42, 36, 0)), None);
        assert_eq!(name(61000, map(10, 0, 0, 0)), None);
        assert_eq!(name(61000, map(61, 45, 40, 0)), None);
        // Not in the table.
        assert_eq!(name(63000, map(60, 39, 51, 0)), None);
        assert_eq!(name(0, map(0, 0, 0, 0)), None);
    }
}
