//! Locations read from the save: where the character being played is, for
//! the games whose manifest names a [`LocationFormat`]. A new snapshot gets
//! one unless the player typed a location (see `take`). Either way it
//! records the play times of its main save files ([`play_times`]), so the
//! game's next snapshot can tell which character was played without
//! unzipping it.

pub(crate) mod ds1r;
pub(crate) mod ds2;
pub(crate) mod ds3;
pub(crate) mod sekiro;
pub(crate) mod sl2;
pub(crate) mod summary;

use crate::{LocationFormat, characters::elden_ring, snapshot::PlayTimes};
use std::collections::BTreeMap;

/// The play times a main save file records (see [`PlayTimes`]), or `None`
/// when it isn't a readable save of the game.
type ReadPlayTimes = fn(&[u8]) -> Option<PlayTimes>;
/// Where the character being played is in a main save file, given the play
/// times of the same file in the game's previous snapshot.
type Detect = fn(&[u8], Option<&PlayTimes>) -> Option<String>;

/// How a game's location is read.
struct Game {
    /// The main save files, in the order [`location`] prefers them.
    main_files: &'static [&'static str],
    play_times: ReadPlayTimes,
    detect: Detect,
}

impl Game {
    fn of(format: LocationFormat) -> Self {
        let (main_files, play_times, detect): (&[&str], ReadPlayTimes, Detect) = match format {
            LocationFormat::EldenRing => (
                &elden_ring::MAIN_FILES,
                elden_ring::play_times,
                elden_ring::detect_location,
            ),
            LocationFormat::Sekiro => (
                &sekiro::MAIN_FILES,
                sekiro::play_times,
                sekiro::detect_location,
            ),
            LocationFormat::Ds1r => (&ds1r::MAIN_FILES, ds1r::play_times, ds1r::detect_location),
            LocationFormat::Ds2 => (&ds2::MAIN_FILES, ds2::play_times, ds2::detect_location),
            LocationFormat::Ds2Sotfs => (
                &ds2::SOTFS_MAIN_FILES,
                ds2::sotfs_play_times,
                ds2::detect_sotfs_location,
            ),
            LocationFormat::Ds3 => (&ds3::MAIN_FILES, ds3::play_times, ds3::detect_location),
        };
        Self {
            main_files,
            play_times,
            detect,
        }
    }

    /// The main save files in `files`, the first of each name ignoring
    /// letter case, in the order [`location`] prefers them.
    fn main_files<'a>(&self, files: &'a [(String, Vec<u8>)]) -> Vec<&'a (String, Vec<u8>)> {
        self.main_files
            .iter()
            .filter_map(|main| {
                files
                    .iter()
                    .find(|(path, _)| path.eq_ignore_ascii_case(main))
            })
            .collect()
    }
}

/// A main save file in the game's previous snapshot, as [`location`] gets
/// it.
pub(crate) enum Previous {
    /// Its play times, as the snapshot's metadata recorded them.
    PlayTimes(PlayTimes),
    /// Its contents, read from the snapshot's payload.
    Contents(Vec<u8>),
}

/// Where the character being played is in a new snapshot's `files` (paths
/// in the save directory, and contents), named for the snapshot's location.
/// Only the game's main save file is read: Sekiro's `S0000.sl2`, Dark Souls
/// Remastered's `DRAKS0005.sl2`, Dark Souls II's `DARKSII0000.sl2` or
/// `DS2SOFS0000.sl2`, Dark Souls III's `DS30000.sl2`, or Elden Ring's
/// `ER0000.sl2` (Seamless Co-op's `.co2` when that's the one that changed),
/// never `practicing/ER0000.sl2` or a backup. The game's previous snapshot
/// tells which character was played: `unchanged` says whether a file, by its
/// path, is the same as there, and `previous` gets it from there, as its
/// recorded play times or its contents. Only the file that changed is asked
/// for, so a main file that didn't change is never unzipped. `None` on any
/// doubt.
pub(crate) fn location(
    format: LocationFormat,
    files: &[(String, Vec<u8>)],
    unchanged: impl Fn(&str) -> bool,
    previous: impl FnOnce(&str) -> Option<Previous>,
) -> Option<String> {
    let game = Game::of(format);
    let candidates = game.main_files(files);
    // The file that changed since the previous snapshot (or is new) is the
    // one being played; otherwise the first, which is as it was.
    match candidates.iter().find(|(path, _)| !unchanged(path)) {
        Some((path, current)) => {
            let previous = previous(path).and_then(|previous| match previous {
                Previous::PlayTimes(play_times) => Some(play_times),
                Previous::Contents(bytes) => (game.play_times)(&bytes),
            });
            (game.detect)(current, previous.as_ref())
        }
        None => {
            // Compared with itself, no slot changed: the same as having no
            // previous snapshot.
            let (_, current) = candidates.first()?;
            (game.detect)(current, None)
        }
    }
}

/// The play times of the main save files in `files` (as [`location`] picks
/// them), by path, for a new snapshot's metadata to record (see
/// [`PlayTimes`]). A file that isn't a readable save has none.
pub(crate) fn play_times(
    format: LocationFormat,
    files: &[(String, Vec<u8>)],
) -> BTreeMap<String, PlayTimes> {
    let game = Game::of(format);
    game.main_files(files)
        .into_iter()
        .filter_map(|(path, bytes)| Some((path.clone(), (game.play_times)(bytes)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Previous, ds1r, ds2, ds3, sekiro};
    use crate::{
        LocationFormat, api,
        characters::elden_ring::fake,
        snapshot::{LocationSource, METADATA_FILE, PAYLOAD_FILE, SnapshotMetadata},
        test_support::{Fixture, STEAM_ID},
        types::*,
    };
    use camino::{Utf8Path, Utf8PathBuf};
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

    /// [`back_up`], and the snapshot's directory.
    fn back_up_into(
        fixture: &Fixture,
        game: &str,
        location: Option<&str>,
    ) -> (Utf8PathBuf, SnapshotMetadata) {
        let backup = api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: game.into(),
                location: location.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap();
        (backup.snapshot_dir.into(), backup.metadata.unwrap())
    }

    /// Replaces a snapshot's `payload.zip` with a file that isn't a zip.
    fn break_payload(dir: &Utf8Path) {
        fs::write(dir.join(PAYLOAD_FILE), b"not a zip").unwrap();
    }

    /// Detection of the game's main file `main`, changed from `before` to
    /// `after`, from `before`'s recorded play times. Detection from `before`
    /// itself must say the same.
    fn detected_after(
        format: LocationFormat,
        main: &str,
        before: &[u8],
        after: &[u8],
    ) -> Option<String> {
        let recorded = super::play_times(format, &[(main.to_string(), before.to_vec())]);
        let files = [(main.to_string(), after.to_vec())];
        let from_play_times = super::location(
            format,
            &files,
            |_| false,
            |path| recorded.get(path).copied().map(Previous::PlayTimes),
        );
        let from_contents = super::location(
            format,
            &files,
            |_| false,
            |_| Some(Previous::Contents(before.to_vec())),
        );
        assert_eq!(from_play_times, from_contents, "{format:?}, {main}");
        from_play_times
    }

    #[test]
    fn recorded_play_times_tell_the_same_location_as_the_previous_file() {
        /// A save of the game with characters (slot, play time, place ID).
        type Save = fn(&[(usize, u32, u32)]) -> Vec<u8>;
        /// Two place IDs, and the names detection gives them.
        type Places = [(u32, &'static str); 2];
        let games: [(LocationFormat, &str, Save, Places); 6] = [
            (
                LocationFormat::Sekiro,
                "S0000.sl2",
                sekiro_characters,
                [(1100, "Ashina Outskirts"), (1120, "Ashina Reservoir")],
            ),
            (
                LocationFormat::Ds1r,
                "DRAKS0005.sl2",
                ds1r_save,
                [(1020, "Firelink Shrine"), (1010, "Undead Burg")],
            ),
            (
                LocationFormat::Ds2,
                "DARKSII0000.sl2",
                |characters| ds2_save(ds2::fake::ORIGINAL, characters),
                [(10_040_000, "Majula"), (10_020_000, "Things Betwixt")],
            ),
            (
                LocationFormat::Ds2Sotfs,
                "DS2SOFS0000.sl2",
                |characters| ds2_save(ds2::fake::SOTFS, characters),
                [(10_150_000, "Aldia's Keep"), (10_040_000, "Majula")],
            ),
            (
                LocationFormat::Ds3,
                "DS30000.sl2",
                ds3_save,
                [(5100, "The Ringed City"), (4005, "Firelink Shrine")],
            ),
            (
                LocationFormat::Ds3,
                "DS30000.co2",
                ds3_save,
                [(5100, "The Ringed City"), (4005, "Firelink Shrine")],
            ),
        ];
        for (format, main, save, [(first_place, first), (second_place, second)]) in games {
            let most_played = (0, 100_000, first_place);
            let other = |seconds| (3, seconds, second_place);
            let cases = [
                // The other character was played.
                (
                    vec![most_played, other(500)],
                    vec![most_played, other(560)],
                    Some(second),
                ),
                // Neither was: the most played.
                (
                    vec![most_played, other(500)],
                    vec![most_played, other(500)],
                    Some(first),
                ),
                // Both were: which last is unknown.
                (
                    vec![most_played, other(500)],
                    vec![(0, 100_001, first_place), other(560)],
                    None,
                ),
                // The other is new, at no play time.
                (vec![most_played], vec![most_played, other(0)], Some(second)),
                // The other was deleted.
                (
                    vec![most_played, other(500)],
                    vec![most_played],
                    Some(first),
                ),
            ];
            for (before, after, expected) in cases {
                assert_eq!(
                    detected_after(format, main, &save(&before), &save(&after)).as_deref(),
                    expected,
                    "{main}: {before:?} → {after:?}"
                );
            }
            // A previous file that isn't a readable save records nothing,
            // and is no previous file.
            let after = save(&[most_played, other(560)]);
            assert!(super::play_times(format, &[(main.into(), b"BND4".to_vec())]).is_empty());
            assert_eq!(
                detected_after(format, main, b"BND4", &after).as_deref(),
                Some(first),
                "{main}"
            );
        }
    }

    #[test]
    fn recorded_elden_ring_play_times_tell_the_same_location_as_the_previous_file() {
        let base = fake::fixture("played-before.sl2");
        let [zero, six, nine] = [0, 6, 9].map(|slot| fake::seconds_played(&base, slot));
        let six_played = fake::with_play_time(&base, 6, true, six + 73);
        let cases = [
            // Slot 6 was played.
            (base.clone(), six_played.clone(), Some("Limgrave")),
            // None was: the most played.
            (base.clone(), base.clone(), Some("Roundtable Hold")),
            // Slots 0 and 6 were.
            (
                base.clone(),
                fake::with_play_time(&six_played, 0, true, zero + 1),
                None,
            ),
            // Slot 6 is new.
            (
                fake::with_play_time(&base, 6, false, six),
                base.clone(),
                Some("Limgrave"),
            ),
            // Slot 9 isn't in use, and its play time changed: no character
            // was played.
            (
                base.clone(),
                fake::with_play_time(&base, 9, false, nine + 60),
                Some("Roundtable Hold"),
            ),
            // Slot 9 is new, at the play time it had while not in use (its
            // summary is in Limgrave).
            (
                base.clone(),
                fake::with_play_time(&base, 9, true, nine),
                Some("Limgrave"),
            ),
            // Another account's save: as if there were no previous one.
            (
                fake::with_account(&base, fake::FIXTURE_ID + 1),
                six_played.clone(),
                Some("Roundtable Hold"),
            ),
        ];
        for main in crate::characters::elden_ring::MAIN_FILES {
            for (index, (before, after, expected)) in cases.iter().enumerate() {
                assert_eq!(
                    detected_after(LocationFormat::EldenRing, main, before, after).as_deref(),
                    *expected,
                    "{main}, case {index}"
                );
            }
        }
        let recorded = super::play_times(
            LocationFormat::EldenRing,
            &[("ER0000.sl2".into(), base.clone())],
        )["ER0000.sl2"];
        assert_eq!(recorded.steam_id64, Some(fake::FIXTURE_ID));
        assert_eq!(recorded.seconds_played[6], Some(six));
        // Not in use: no play time, though the save has one.
        assert!(nine > 0);
        assert_eq!(recorded.seconds_played[9], None);
    }

    #[test]
    fn a_previous_snapshot_s_play_times_spare_unzipping_it() {
        let fixture = Fixture::elden_ring(&fake::played_with_graces("played-before.sl2"));
        // A typed location: nothing is detected, but the play times are
        // recorded, for the main save only.
        let (dir, typed) = back_up_into(&fixture, "elden-ring", Some("Margit"));
        assert_eq!(
            located(&typed),
            (Some("Margit"), Some(LocationSource::Player))
        );
        assert_eq!(typed.play_times.keys().collect::<Vec<_>>(), ["ER0000.sl2"]);
        // The payload can't be read now: only the play times can tell that
        // slot 6 was played since.
        break_payload(&dir);
        fs::write(
            fixture.save_dir.join("ER0000.sl2"),
            fake::played_with_graces("played-after.sl2"),
        )
        .unwrap();
        assert_eq!(
            located(&back_up(&fixture, "elden-ring", None)),
            (
                Some("Limgrave — Agheel Lake North"),
                Some(LocationSource::Detected)
            )
        );
    }

    #[test]
    fn without_play_times_for_the_changed_file_the_previous_snapshot_is_unzipped() {
        // Which recorded play times the previous snapshot loses (`None`:
        // the whole field, as when an older version rewrote its metadata),
        // whether its payload can still be read, and the location found
        // when the co-op save changed.
        let cases = [
            (None, true, "Limgrave"),
            (None, false, "Roundtable Hold"),
            (Some("ER0000.co2"), true, "Limgrave"),
            (Some("ER0000.co2"), false, "Roundtable Hold"),
            // Only the unchanged file's: the changed file's are used.
            (Some("ER0000.sl2"), false, "Limgrave"),
        ];
        for (lost, readable, expected) in cases {
            let before = fake::fixture("played-before.sl2");
            let fixture = Fixture::elden_ring(&before);
            let co2 = fixture.save_dir.join("ER0000.co2");
            fs::write(&co2, &before).unwrap();
            let (dir, previous) = back_up_into(&fixture, "elden-ring", None);
            assert_eq!(previous.play_times.len(), 2);
            let path = dir.join(METADATA_FILE);
            let mut metadata: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            match lost {
                None => metadata.as_object_mut().unwrap().remove("play_times"),
                Some(file) => metadata["play_times"].as_object_mut().unwrap().remove(file),
            }
            .unwrap();
            fs::write(&path, serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();
            if !readable {
                break_payload(&dir);
            }
            fs::write(&co2, fake::fixture("played-after.sl2")).unwrap();
            assert_eq!(
                back_up(&fixture, "elden-ring", None).location.as_deref(),
                Some(expected),
                "{lost:?} lost, readable: {readable}"
            );
        }
    }

    #[test]
    fn rewriting_a_snapshot_s_metadata_keeps_its_play_times() {
        let fixture = Fixture::elden_ring(&fake::fixture("played-before.sl2"));
        let ctx = fixture.ctx();
        let id = api::quicksave(&ctx, &QuickRequest::new("elden-ring"))
            .unwrap()
            .backup
            .snapshot_id
            .unwrap();
        let snapshot_id = crate::store::SnapshotId::parse(&id).unwrap();
        let load = || ctx.snapshots().load(&snapshot_id).unwrap().metadata;
        let recorded = load().play_times;
        assert_eq!(recorded.len(), 1);

        api::label_snapshot(&ctx, &id, Some("before Margit")).unwrap();
        api::move_snapshot(&ctx, &id, Some("Stormveil")).unwrap();
        api::rename_folder(&ctx, "elden-ring", "Stormveil", "Limgrave").unwrap();
        api::set_location(&ctx, &[&id], Some("Gatefront")).unwrap();
        api::set_snapshot_attempts(&ctx, &id, 3).unwrap();
        api::quickload(&ctx, &QuickRequest::new("elden-ring")).unwrap();
        // Renaming a location reaches snapshots in the trash too.
        api::delete_snapshot(&ctx, &id).unwrap();
        api::rename_location(&ctx, "elden-ring", "Gatefront", "Gatefront Ruins").unwrap();
        api::restore_from_trash(&ctx, &id).unwrap();
        api::remove_folder(&ctx, "elden-ring", "Limgrave").unwrap();

        let metadata = load();
        assert_eq!(
            (
                metadata.label.as_deref(),
                metadata.location.as_deref(),
                metadata.attempts
            ),
            (Some("before Margit"), Some("Gatefront Ruins"), 4)
        );
        assert_eq!(metadata.play_times, recorded);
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
        // Its play times are recorded, as no slot in use.
        assert_eq!(
            metadata.play_times.keys().collect::<Vec<_>>(),
            ["ER0000.sl2"]
        );
        assert_eq!(metadata.play_times["ER0000.sl2"].seconds_played, [None; 10]);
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
                Some(Previous::Contents(before.clone()))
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

    fn sekiro_characters(characters: &[(usize, u32, u32)]) -> Vec<u8> {
        let characters: Vec<_> = characters
            .iter()
            .map(
                |&(slot, seconds_played, place_id)| sekiro::fake::Character {
                    slot,
                    seconds_played,
                    place_id,
                },
            )
            .collect();
        sekiro::fake::save(&characters)
    }

    fn sekiro_save(slot_3_seconds: u32) -> Vec<u8> {
        sekiro_characters(&[(0, 310_765, 1100), (3, slot_3_seconds, 1120)])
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
