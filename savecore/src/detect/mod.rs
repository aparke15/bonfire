//! Locations read from the save: where the character being played is, for
//! the games whose manifest names a [`LocationFormat`]. A new snapshot gets
//! one unless the player typed a location (see `take`).

pub(crate) mod ds1r;
pub(crate) mod ds2;
pub(crate) mod ds3;
pub(crate) mod sekiro;
pub(crate) mod sl2;
pub(crate) mod summary;

use crate::{LocationFormat, characters::elden_ring};

/// A game's detection: where the character being played is in its main save
/// file, given the same file from the game's previous snapshot.
type Detect = fn(&[u8], Option<&[u8]>) -> Option<String>;

/// Where the character being played is in a new snapshot's `files` (paths
/// in the save directory, and contents), named for the snapshot's location.
/// Only the game's main save file is read: Sekiro's `S0000.sl2`, Dark Souls
/// Remastered's `DRAKS0005.sl2`, Dark Souls II's `DARKSII0000.sl2` or
/// `DS2SOFS0000.sl2`, Dark Souls III's `DS30000.sl2`, or Elden Ring's
/// `ER0000.sl2` (Seamless Co-op's `.co2` when that's the one that changed),
/// never `practicing/ER0000.sl2` or a backup. The game's previous snapshot
/// tells which character was played: `unchanged` says whether a file, by its
/// path, is the same as there, and `previous` reads it from there. Only the
/// file that changed is read from the previous snapshot, so a main file that
/// didn't change is never unzipped. `None` on any doubt.
pub(crate) fn location(
    format: LocationFormat,
    files: &[(String, Vec<u8>)],
    unchanged: impl Fn(&str) -> bool,
    previous: impl FnOnce(&str) -> Option<Vec<u8>>,
) -> Option<String> {
    let (main_files, detect): (&[&str], Detect) = match format {
        LocationFormat::EldenRing => (&elden_ring::MAIN_FILES, elden_ring::detect_location),
        LocationFormat::Sekiro => (&sekiro::MAIN_FILES, sekiro::detect_location),
        LocationFormat::Ds1r => (&ds1r::MAIN_FILES, ds1r::detect_location),
        LocationFormat::Ds2 => (&ds2::MAIN_FILES, ds2::detect_location),
        LocationFormat::Ds2Sotfs => (&ds2::SOTFS_MAIN_FILES, ds2::detect_sotfs_location),
        LocationFormat::Ds3 => (&ds3::MAIN_FILES, ds3::detect_location),
    };
    let candidates: Vec<_> = main_files
        .iter()
        .filter_map(|main| {
            files
                .iter()
                .find(|(path, _)| path.eq_ignore_ascii_case(main))
        })
        .collect();
    // The file that changed since the previous snapshot (or is new) is the
    // one being played; otherwise the first, which is as it was.
    match candidates.iter().find(|(path, _)| !unchanged(path)) {
        Some((path, current)) => detect(current, previous(path).as_deref()),
        None => {
            let (_, current) = candidates.first()?;
            detect(current, Some(current))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ds1r, ds2, ds3, sekiro};
    use crate::{
        api,
        characters::elden_ring::fake,
        snapshot::{LocationSource, SnapshotMetadata},
        test_support::{Fixture, STEAM_ID},
        types::*,
    };
    use std::fs;

    const ME: u64 = 76_561_198_000_000_000;

    fn back_up(fixture: &Fixture, game: &str, location: Option<&str>) -> SnapshotMetadata {
        api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: game.into(),
                location: location.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap()
        .metadata
        .unwrap()
    }

    fn located(metadata: &SnapshotMetadata) -> (Option<&str>, Option<LocationSource>) {
        (metadata.location.as_deref(), metadata.location_source)
    }

    #[test]
    fn new_snapshots_get_the_played_character_s_location() {
        let fixture = Fixture::elden_ring(&fake::played_with_graces("played-before.sl2"));
        // No previous snapshot: the most played character, in Roundtable Hold.
        let first = back_up(&fixture, "elden-ring", None);
        assert_eq!(
            located(&first),
            (
                Some("Roundtable Hold — Table of Lost Grace"),
                Some(LocationSource::Detected)
            )
        );
        // Then slot 6 is played, in Limgrave, last rested at Agheel Lake North.
        fs::write(
            fixture.save_dir.join("ER0000.sl2"),
            fake::played_with_graces("played-after.sl2"),
        )
        .unwrap();
        let second = back_up(&fixture, "elden-ring", None);
        assert_eq!(
            located(&second),
            (
                Some("Limgrave — Agheel Lake North"),
                Some(LocationSource::Detected)
            )
        );
        // The snapshot list shows it.
        let listed = api::list_snapshots(
            &fixture.ctx(),
            Some("elden-ring"),
            &SnapshotFilter::Location("limgrave — agheel lake north".into()),
        )
        .unwrap();
        assert_eq!(listed.snapshots.len(), 1);
        assert_eq!(
            listed.snapshots[0].location.as_deref(),
            Some("Limgrave — Agheel Lake North")
        );
    }

    #[test]
    fn a_typed_location_is_never_overwritten() {
        let fixture = Fixture::elden_ring(&fake::fixture("played-after.sl2"));
        let typed = back_up(&fixture, "elden-ring", Some(" Margit, again "));
        assert_eq!(
            located(&typed),
            (Some("Margit, again"), Some(LocationSource::Player))
        );

        // Changing a detected location makes it the player's.
        let detected = back_up(&fixture, "elden-ring", None);
        assert_eq!(detected.location_source, Some(LocationSource::Detected));
        let ctx = fixture.ctx();
        let id = ctx
            .snapshots()
            .list(Some("elden-ring"), crate::store::Location::Live)
            .unwrap()[0]
            .id
            .clone();
        api::set_location(&ctx, &[id.to_string()], Some("Agheel Lake North")).unwrap();
        let metadata = ctx.snapshots().load(&id).unwrap().metadata;
        assert_eq!(
            located(&metadata),
            (Some("Agheel Lake North"), Some(LocationSource::Player))
        );
        api::set_location(&ctx, &[id.to_string()], None).unwrap();
        let metadata = ctx.snapshots().load(&id).unwrap().metadata;
        assert_eq!(located(&metadata), (None, None));
    }

    #[test]
    fn only_the_main_save_file_is_read() {
        // The main save has no characters; the practice save and the backup
        // do, but aren't the game being played.
        let fixture = Fixture::elden_ring(&fake::save(ME, &[]));
        let played = fake::fixture("played-after.sl2");
        fs::create_dir_all(fixture.save_dir.join("practicing")).unwrap();
        fs::write(fixture.save_dir.join("practicing/ER0000.sl2"), &played).unwrap();
        fs::write(fixture.save_dir.join("ER0000.sl2.bak"), &played).unwrap();
        let metadata = back_up(&fixture, "elden-ring", None);
        assert_eq!(metadata.files.len(), 3);
        assert_eq!(located(&metadata), (None, None));
    }

    #[test]
    fn only_a_main_file_that_changed_is_read_from_the_previous_snapshot() {
        let before = fake::fixture("played-before.sl2");
        let after = fake::fixture("played-after.sl2");
        let files = [
            ("ER0000.sl2".to_string(), before.clone()),
            ("ER0000.co2".to_string(), after),
        ];
        let read = std::cell::RefCell::new(Vec::new());
        // The vanilla save is as it was; the co-op one changed.
        let location = super::location(
            crate::LocationFormat::EldenRing,
            &files,
            |path| path == "ER0000.sl2",
            |path| {
                read.borrow_mut().push(path.to_string());
                Some(before.clone())
            },
        );
        assert_eq!(location.as_deref(), Some("Limgrave"));
        assert_eq!(read.into_inner(), ["ER0000.co2"]);
        // Nothing changed: nothing is read, and the first is read as it was.
        let location = super::location(
            crate::LocationFormat::EldenRing,
            &files,
            |_| true,
            |path| panic!("{path} was read from the previous snapshot"),
        );
        assert_eq!(location.as_deref(), Some("Roundtable Hold"));
    }

    #[test]
    fn a_seamless_co_op_save_is_read_when_it_is_the_one_played() {
        let before = fake::fixture("played-before.sl2");
        let fixture = Fixture::elden_ring(&before);
        let co2 = fixture.save_dir.join("ER0000.co2");
        fs::write(&co2, &before).unwrap();
        // Both new: the vanilla save comes first.
        assert_eq!(
            back_up(&fixture, "elden-ring", None).location.as_deref(),
            Some("Roundtable Hold")
        );
        // Only the co-op save changed: it's the one being played.
        fs::write(&co2, fake::fixture("played-after.sl2")).unwrap();
        assert_eq!(
            back_up(&fixture, "elden-ring", None).location.as_deref(),
            Some("Limgrave")
        );
    }

    fn sekiro_save(slot_3_seconds: u32) -> Vec<u8> {
        sekiro::fake::save(&[
            sekiro::fake::Character {
                slot: 0,
                seconds_played: 310_765,
                place_id: 1100,
            },
            sekiro::fake::Character {
                slot: 3,
                seconds_played: slot_3_seconds,
                place_id: 1120,
            },
        ])
    }

    #[test]
    fn new_sekiro_snapshots_get_the_played_character_s_place() {
        let fixture = Fixture::sekiro(&sekiro_save(232_020));
        // No previous snapshot: the most played character.
        assert_eq!(
            located(&back_up(&fixture, "sekiro", None)),
            (Some("Ashina Outskirts"), Some(LocationSource::Detected))
        );
        // Then slot 3 is played.
        fs::write(fixture.save_dir.join("S0000.sl2"), sekiro_save(232_120)).unwrap();
        assert_eq!(
            located(&back_up(&fixture, "sekiro", None)),
            (Some("Ashina Reservoir"), Some(LocationSource::Detected))
        );
        // A typed location wins.
        assert_eq!(
            located(&back_up(&fixture, "sekiro", Some("Genichiro"))),
            (Some("Genichiro"), Some(LocationSource::Player))
        );
    }

    #[test]
    fn only_sekiro_s_main_save_file_is_read() {
        // The main save has no characters; the game's backup does.
        let fixture = Fixture::sekiro(&sekiro::fake::save(&[]));
        let backup = fixture.save_dir.join("S0000.sl2.bak");
        fs::write(&backup, sekiro_save(1)).unwrap();
        let metadata = back_up(&fixture, "sekiro", None);
        assert_eq!(metadata.files.len(), 2);
        assert_eq!(located(&metadata), (None, None));
        // Even when only the backup changed since.
        fs::write(&backup, sekiro_save(2)).unwrap();
        assert_eq!(located(&back_up(&fixture, "sekiro", None)), (None, None));
    }

    fn ds3_save(characters: &[(usize, u32, u32)]) -> Vec<u8> {
        let characters: Vec<_> = characters
            .iter()
            .map(|&(slot, seconds_played, place_id)| ds3::fake::Character {
                slot,
                seconds_played,
                place_id,
                ..Default::default()
            })
            .collect();
        ds3::fake::save(&characters)
    }

    #[test]
    fn new_ds3_snapshots_get_the_played_character_s_place() {
        let fixture = Fixture::ds3();
        let save = fixture.save_file();
        fs::write(&save, ds3_save(&[(0, 149_461, 5100), (4, 900, 4005)])).unwrap();
        // No previous snapshot: the most played character.
        assert_eq!(
            located(&back_up(&fixture, "ds3", None)),
            (Some("The Ringed City"), Some(LocationSource::Detected))
        );
        // Then slot 4 is played.
        fs::write(&save, ds3_save(&[(0, 149_461, 5100), (4, 960, 4005)])).unwrap();
        assert_eq!(
            located(&back_up(&fixture, "ds3", None)),
            (Some("Firelink Shrine"), Some(LocationSource::Detected))
        );
        // A typed location wins.
        assert_eq!(
            located(&back_up(&fixture, "ds3", Some("Nameless King"))),
            (Some("Nameless King"), Some(LocationSource::Player))
        );
    }

    #[test]
    fn ds3_s_main_save_is_read_or_seamless_co_op_s_but_never_the_backup() {
        let fixture = Fixture::ds3();
        fs::write(fixture.save_file(), ds3_save(&[(0, 100, 5100)])).unwrap();
        let backup = fixture.save_dir.join("DS30000.sl2.bak");
        fs::write(&backup, ds3_save(&[(0, 999, 4005)])).unwrap();
        let co2 = fixture.save_dir.join("DS30000.co2");
        fs::write(&co2, ds3_save(&[(0, 200, 4005)])).unwrap();
        // All new: the main save comes first.
        assert_eq!(
            back_up(&fixture, "ds3", None).location.as_deref(),
            Some("The Ringed City")
        );
        // Only the backup changed since: still the main save.
        fs::write(&backup, ds3_save(&[(0, 1000, 4005)])).unwrap();
        assert_eq!(
            back_up(&fixture, "ds3", None).location.as_deref(),
            Some("The Ringed City")
        );
        // Only the co-op save changed: it's the one being played.
        fs::write(&co2, ds3_save(&[(0, 260, 4005)])).unwrap();
        assert_eq!(
            back_up(&fixture, "ds3", None).location.as_deref(),
            Some("Firelink Shrine")
        );
    }

    #[test]
    fn another_account_s_snapshot_says_nothing_about_which_character_was_played() {
        let fixture = Fixture::ds3();
        fs::write(
            fixture.save_file(),
            ds3_save(&[(0, 1000, 5100), (4, 500, 4005)]),
        )
        .unwrap();
        assert_eq!(
            back_up(&fixture, "ds3", None).location.as_deref(),
            Some("The Ringed City")
        );
        // Another account's save, where slot 4 has less play time: against
        // the first account's snapshot, slot 4 would look played.
        let other = "76561198000000777";
        let dir = fixture.add_steam_account(other, b"not played");
        fs::write(
            dir.join("DS30000.sl2"),
            ds3_save(&[(0, 1000, 5100), (4, 400, 4005)]),
        )
        .unwrap();
        let theirs = api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: Some(other.into()),
                ..Default::default()
            },
        )
        .unwrap()
        .metadata
        .unwrap();
        assert_eq!(theirs.steam_id64.as_deref(), Some(other));
        assert_eq!(theirs.location.as_deref(), Some("The Ringed City"));
        // And the first account's next snapshot compares with its own.
        fs::write(
            fixture.save_file(),
            ds3_save(&[(0, 1000, 5100), (4, 560, 4005)]),
        )
        .unwrap();
        let mine = api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                steam_id64: Some(STEAM_ID.into()),
                ..Default::default()
            },
        )
        .unwrap()
        .metadata
        .unwrap();
        assert_eq!(mine.location.as_deref(), Some("Firelink Shrine"));
    }

    fn ds1r_save(characters: &[(usize, u32, u32)]) -> Vec<u8> {
        let characters: Vec<_> = characters
            .iter()
            .map(|&(slot, seconds_played, place_id)| ds1r::fake::Character {
                slot,
                seconds_played,
                place_id,
                ..Default::default()
            })
            .collect();
        ds1r::fake::save(&characters)
    }

    #[test]
    fn new_ds1r_snapshots_get_the_played_character_s_place_from_the_main_save() {
        let fixture = Fixture::ds1r(&ds1r_save(&[(0, 187_132, 1020), (1, 1_857, 1010)]));
        let backup = fixture.save_dir.join("DRAKS0005.sl2.bak");
        fs::write(&backup, ds1r_save(&[(0, 187_132, 1020), (1, 1_900, 1201)])).unwrap();
        // No previous snapshot: the most played character.
        assert_eq!(
            located(&back_up(&fixture, "ds1r", None)),
            (Some("Firelink Shrine"), Some(LocationSource::Detected))
        );
        // Only the backup changed since: still the main save.
        fs::write(&backup, ds1r_save(&[(0, 187_132, 1020), (1, 1_950, 1201)])).unwrap();
        assert_eq!(
            back_up(&fixture, "ds1r", None).location.as_deref(),
            Some("Firelink Shrine")
        );
        // Then slot 1 is played.
        fs::write(
            fixture.save_dir.join("DRAKS0005.sl2"),
            ds1r_save(&[(0, 187_132, 1020), (1, 1_900, 1010)]),
        )
        .unwrap();
        assert_eq!(
            back_up(&fixture, "ds1r", None).location.as_deref(),
            Some("Undead Burg")
        );
    }

    fn ds2_save(key: &str, characters: &[(usize, u32, u32)]) -> Vec<u8> {
        let characters: Vec<_> = characters
            .iter()
            .map(|&(slot, seconds_played, place_id)| ds2::fake::Character {
                slot,
                seconds_played,
                place_id,
                ..Default::default()
            })
            .collect();
        ds2::fake::save(key, &characters)
    }

    #[test]
    fn new_ds2_snapshots_get_the_played_character_s_place_in_either_release() {
        let releases = [
            (
                Fixture::ds2 as fn(&[u8]) -> Fixture,
                "ds2",
                "DARKSII0000.sl2",
                ds2::fake::ORIGINAL,
                [(10_040_000, "Majula"), (10_020_000, "Things Betwixt")],
            ),
            (
                Fixture::ds2_sotfs,
                "ds2-sotfs",
                "DS2SOFS0000.sl2",
                ds2::fake::SOTFS,
                [(10_150_000, "Aldia's Keep"), (10_040_000, "Majula")],
            ),
        ];
        for (fixture, game, main, key, [(first, first_name), (second, second_name)]) in releases {
            let save = |seconds| ds2_save(key, &[(0, 247_627, first), (1, seconds, second)]);
            let fixture = fixture(&save(60_000));
            // The game's backup changes too, but isn't read.
            let backup = fixture.save_dir.join(format!("{main}.bak"));
            fs::write(&backup, save(60_050)).unwrap();
            assert_eq!(
                located(&back_up(&fixture, game, None)),
                (Some(first_name), Some(LocationSource::Detected)),
                "{game}"
            );
            fs::write(&backup, save(60_070)).unwrap();
            assert_eq!(
                back_up(&fixture, game, None).location.as_deref(),
                Some(first_name),
                "{game}: only the backup changed"
            );
            fs::write(fixture.save_dir.join(main), save(60_100)).unwrap();
            assert_eq!(
                back_up(&fixture, game, None).location.as_deref(),
                Some(second_name),
                "{game}: the second character was played"
            );
        }
    }
}
