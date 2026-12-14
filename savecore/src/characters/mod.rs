//! Moving characters between saves, for games whose manifest names a
//! [`CharacterFormat`]. Characters come from the live save or any snapshot
//! and go into a slot of the live save, with the game closed and a safety
//! snapshot taken first.

pub mod elden_ring;

use crate::{
    CharacterFormat, archive,
    context::{Context, Game},
    process, restore,
    snapshot::SnapshotKind,
    store::LockedSnapshotStore,
    take::{self, Details, SaveReading, Source, Taken},
    types::*,
};
use anyhow::{Context as _, bail};

/// Starts the notes of the safety snapshot a character copy takes.
const SAFETY_NOTE_PREFIX: &str = "before copying a character into slot ";

fn format(game: &Game<'_>) -> anyhow::Result<CharacterFormat> {
    game.manifest.characters.with_context(|| {
        format!(
            "moving characters isn't supported for {} yet",
            game.manifest.name
        )
    })
}

/// The save files that hold characters, of `names`.
fn character_files<'a>(
    format: CharacterFormat,
    names: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    match format {
        CharacterFormat::EldenRing => names
            .filter(|name| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with(".sl2") || lower.ends_with(".co2")
            })
            .map(str::to_string)
            .collect(),
    }
}

/// `wanted`, or the main save file (`.sl2` before `.co2`), among `files`.
fn pick_file(files: &[String], wanted: Option<&str>) -> anyhow::Result<String> {
    if let Some(wanted) = wanted {
        return files
            .iter()
            .find(|file| file.eq_ignore_ascii_case(wanted))
            .cloned()
            .with_context(|| {
                format!("there is no {wanted} here (found: {})", list_or_none(files))
            });
    }
    files
        .iter()
        .find(|file| file.to_ascii_lowercase().ends_with(".sl2"))
        .or_else(|| files.first())
        .cloned()
        .context("no character save file found")
}

fn list_or_none(files: &[String]) -> String {
    if files.is_empty() {
        "none".into()
    } else {
        files.join(", ")
    }
}

/// Where the character being played is in a new snapshot's `files` (paths
/// in the save directory, and contents), named for the snapshot's location.
/// Only the game's main save file is read: `ER0000.sl2`, or `ER0000.co2`
/// when that's the one that changed, never `practicing/ER0000.sl2` or a
/// backup. `previous` gives a file of the game's previous snapshot by its
/// path, which tells which character was played. `None` on any doubt.
pub(crate) fn detect_location(
    format: CharacterFormat,
    files: &[(String, Vec<u8>)],
    previous: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<String> {
    match format {
        CharacterFormat::EldenRing => {
            let candidates: Vec<_> = elden_ring::MAIN_FILES
                .iter()
                .filter_map(|main| {
                    files
                        .iter()
                        .find(|(path, _)| path.eq_ignore_ascii_case(main))
                })
                .map(|(path, bytes)| (bytes.as_slice(), previous(path)))
                .collect();
            // The file that changed since the previous snapshot (or is new)
            // is the one being played; otherwise the first.
            let (current, before) = candidates
                .iter()
                .find(|(current, before)| before.as_deref() != Some(*current))
                .or(candidates.first())?;
            elden_ring::detect_location(current, before.as_deref())
        }
    }
}

fn read_slots(format: CharacterFormat, bytes: &[u8]) -> anyhow::Result<(u64, Vec<CharacterSlot>)> {
    match format {
        CharacterFormat::EldenRing => {
            let info = elden_ring::read(bytes)?;
            let slots = info
                .slots
                .into_iter()
                .map(|slot| CharacterSlot {
                    slot: slot.index + 1,
                    active: slot.active,
                    name: slot.name,
                    level: slot.level,
                    checksum_ok: slot.checksum_ok,
                })
                .collect();
            Ok((info.steam_id64, slots))
        }
    }
}

/// Reads the live save (see [`take::read_save`]).
fn read_live<'a>(
    ctx: &'a Context,
    game: Game<'a>,
    steam_id64: Option<&str>,
) -> anyhow::Result<SaveReading<'a>> {
    let steam_id64 = steam_id64.map(str::to_string);
    take::read_save(ctx, game, Source::Resolve { steam_id64 })
}

/// The character files in the live save.
fn live_files(format: CharacterFormat, live: &SaveReading<'_>) -> Vec<String> {
    character_files(
        format,
        live.contents().iter().map(|(name, _)| name.as_str()),
    )
}

/// The contents of `file`, one of [`live_files`].
fn live_bytes(live: &SaveReading<'_>, file: &str) -> anyhow::Result<Vec<u8>> {
    live.contents()
        .iter()
        .find(|(name, _)| name == file)
        .map(|(_, bytes)| bytes.clone())
        .context("the save file disappeared while reading")
}

/// A character file read from a snapshot.
struct FromSnapshot {
    id: String,
    dir: String,
    files: Vec<String>,
    file: String,
    bytes: Vec<u8>,
}

/// A file from a snapshot, checked against the snapshot's recorded hash.
fn snapshot_file(
    ctx: &Context,
    game_slug: &str,
    reference: &str,
    format: CharacterFormat,
    wanted: Option<&str>,
) -> anyhow::Result<FromSnapshot> {
    let store = ctx.snapshots();
    let loaded = store.load_ref(&store.resolve(reference)?)?;
    if loaded.metadata.game_slug != game_slug {
        bail!(
            "snapshot {} is of {}, not {game_slug}",
            loaded.summary.id,
            loaded.metadata.game_slug
        );
    }
    let files = character_files(
        format,
        loaded.metadata.files.iter().map(|file| file.path.as_str()),
    );
    let file = pick_file(&files, wanted)?;
    let mut entries = archive::read_entries(&loaded.archive_path, &[file.as_str()])?;
    let (_, bytes) = entries
        .pop()
        .context("the snapshot's archive is missing the file")?;
    let recorded = loaded
        .metadata
        .files
        .iter()
        .find(|entry| entry.path == file);
    if recorded.is_none_or(|entry| entry.sha256 != archive::sha256_bytes(&bytes)) {
        bail!(
            "{file} in snapshot {} doesn't match its recorded checksum",
            loaded.summary.id
        );
    }
    Ok(FromSnapshot {
        id: loaded.summary.id,
        dir: loaded.dir.into_string(),
        files,
        file,
        bytes,
    })
}

pub(crate) fn list(ctx: &Context, request: &CharactersRequest) -> anyhow::Result<CharactersResult> {
    let game = ctx.game(&request.game_slug)?;
    let format = format(&game)?;
    let slug = game.manifest.slug.clone();
    let (snapshot, location, files, file, bytes) = match &request.snapshot {
        Some(reference) => {
            let found = snapshot_file(ctx, &slug, reference, format, request.file.as_deref())?;
            (
                Some(found.id),
                found.dir,
                found.files,
                found.file,
                found.bytes,
            )
        }
        None => {
            let live = read_live(ctx, game, request.steam_id64.as_deref())?;
            let files = live_files(format, &live);
            let file = pick_file(&files, request.file.as_deref())?;
            let bytes = live_bytes(&live, &file)?;
            (None, live.dir().to_string(), files, file, bytes)
        }
    };
    let (steam_id64, slots) =
        read_slots(format, &bytes).with_context(|| format!("can't read characters from {file}"))?;
    Ok(CharactersResult {
        game_slug: slug,
        snapshot,
        location,
        files,
        file,
        steam_id64: steam_id64.to_string(),
        slots,
    })
}

/// Copies a character into the live save. `store` takes the safety snapshot.
pub(crate) fn copy(
    ctx: &Context,
    store: &LockedSnapshotStore<'_>,
    request: &CopyCharacterRequest,
) -> anyhow::Result<CopyCharacterResult> {
    let game = ctx.game(&request.game_slug)?;
    let format = format(&game)?;
    let slug = game.manifest.slug.clone();
    for slot in [request.from_slot, request.to_slot] {
        if !(1..=elden_ring::SLOT_COUNT).contains(&slot) {
            bail!(
                "slot {slot} doesn't exist (slots are 1 to {})",
                elden_ring::SLOT_COUNT
            );
        }
    }
    if !process::activity_warnings(game.manifest, ctx.processes())?.is_empty() {
        bail!(
            "{} is running; close the game before moving characters",
            game.manifest.name
        );
    }

    let live = read_live(ctx, game, request.steam_id64.as_deref())?;
    let live_files = live_files(format, &live);

    let (source_file, source) = match &request.from_snapshot {
        Some(reference) => {
            let found = snapshot_file(ctx, &slug, reference, format, request.from_file.as_deref())?;
            (found.file, found.bytes)
        }
        None => {
            let file = pick_file(&live_files, request.from_file.as_deref())?;
            let bytes = live_bytes(&live, &file)?;
            (file, bytes)
        }
    };
    let target_file = pick_file(
        &live_files,
        Some(request.to_file.as_deref().unwrap_or(&source_file)),
    )
    .context("the live save has no matching file to copy into; pick one")?;
    let mut target = live_bytes(&live, &target_file)?;

    let (_, target_slots) = read_slots(format, &target)
        .with_context(|| format!("can't read characters from the live {target_file}"))?;
    let occupied = &target_slots[request.to_slot - 1];
    if occupied.active && !request.replace {
        bail!(
            "slot {} already holds {}; choose to replace it, or pick an empty slot",
            request.to_slot,
            occupied.name.as_deref().unwrap_or("a character")
        );
    }

    let report = match format {
        CharacterFormat::EldenRing => elden_ring::copy_character(
            &source,
            request.from_slot - 1,
            &mut target,
            request.to_slot - 1,
        )?,
    };

    // Keep the live save as it is now, unless a snapshot already has it.
    let save_dir = live.dir().to_owned();
    let details = Details {
        notes: Some(format!("{SAFETY_NOTE_PREFIX}{}", request.to_slot)),
        ..Default::default()
    };
    let (safety_backup, current_save_matches, pruned) =
        match live.take(store, SnapshotKind::Safety, details, ctx.now())? {
            Taken::Created { backup, pruned } => (backup.snapshot_id, None, pruned),
            Taken::Unchanged { matches } => (None, Some(matches.to_string()), Vec::new()),
        };

    restore::apply(&save_dir, &[(target_file.clone(), target)]).map_err(|error| {
        match &safety_backup {
            Some(id) => error.context(format!(
                "copying failed; your previous save is in snapshot {id}"
            )),
            None => error.context("copying failed"),
        }
    })?;

    Ok(CopyCharacterResult {
        game_slug: slug,
        save_dir: save_dir.into_string(),
        file: target_file,
        from_slot: request.from_slot,
        to_slot: request.to_slot,
        name: report.name,
        replaced: report.replaced,
        steam_id_changed: report
            .steam_id_changed
            .map(|(from, to)| (from.to_string(), to.to_string())),
        safety_backup,
        current_save_matches,
        pruned,
    })
}

#[cfg(test)]
mod tests {
    use super::elden_ring::fake::{self, Character};
    use crate::{
        api,
        snapshot::{LocationSource, SnapshotMetadata},
        test_support::Fixture,
        types::*,
    };
    use std::fs;

    const ME: u64 = 76_561_198_000_000_000;
    const FRIEND: u64 = 76_561_198_000_000_777;

    fn live(fixture: &Fixture) -> Vec<u8> {
        fs::read(fixture.save_dir.join("ER0000.sl2")).unwrap()
    }

    fn names(result: &CharactersResult) -> Vec<Option<String>> {
        result.slots.iter().map(|slot| slot.name.clone()).collect()
    }

    #[test]
    fn copies_from_a_snapshot_into_the_live_save_with_a_safety_snapshot() {
        let fixture = Fixture::elden_ring(&fake::save(
            ME,
            &[Character {
                slot: 0,
                name: "Runner",
                level: 1,
                fill: 7,
            }],
        ));
        let ctx = fixture.ctx();
        let snapshot = api::backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "elden-ring".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        // Play on: the runner's slot now holds someone else.
        fs::write(
            fixture.save_dir.join("ER0000.sl2"),
            fake::save(
                ME,
                &[Character {
                    slot: 0,
                    name: "Main",
                    level: 150,
                    fill: 3,
                }],
            ),
        )
        .unwrap();

        let from_snapshot = api::list_characters(
            &ctx,
            &CharactersRequest {
                game_slug: "elden-ring".into(),
                snapshot: Some(snapshot.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(from_snapshot.file, "ER0000.sl2");
        assert_eq!(from_snapshot.steam_id64, ME.to_string());
        assert_eq!(names(&from_snapshot)[0].as_deref(), Some("Runner"));

        let request = CopyCharacterRequest {
            game_slug: "elden-ring".into(),
            from_snapshot: Some(snapshot.clone()),
            from_slot: 1,
            to_slot: 1,
            ..Default::default()
        };
        let error = api::copy_character(&ctx, &request).unwrap_err();
        assert!(
            format!("{error:#}").contains("already holds Main"),
            "{error:#}"
        );

        let result = api::copy_character(
            &ctx,
            &CopyCharacterRequest {
                to_slot: 2,
                ..request
            },
        )
        .unwrap();
        assert_eq!(result.name.as_deref(), Some("Runner"));
        assert_eq!(result.replaced, None);
        let safety = result.safety_backup.unwrap();

        let now = api::list_characters(
            &ctx,
            &CharactersRequest {
                game_slug: "elden-ring".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(names(&now)[0].as_deref(), Some("Main"));
        assert_eq!(names(&now)[1].as_deref(), Some("Runner"));
        assert!(now.slots.iter().all(|slot| slot.checksum_ok));

        // The safety snapshot holds the save from before the copy.
        let before = api::list_characters(
            &ctx,
            &CharactersRequest {
                game_slug: "elden-ring".into(),
                snapshot: Some(safety),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(names(&before)[1], None);
    }

    #[test]
    fn duplicates_within_the_live_save_and_replaces_on_request() {
        let fixture = Fixture::elden_ring(&fake::save(
            ME,
            &[
                Character {
                    slot: 0,
                    name: "Main",
                    level: 150,
                    fill: 3,
                },
                Character {
                    slot: 1,
                    name: "Old",
                    level: 5,
                    fill: 4,
                },
            ],
        ));
        let result = api::copy_character(
            &fixture.ctx(),
            &CopyCharacterRequest {
                game_slug: "elden-ring".into(),
                from_slot: 1,
                to_slot: 2,
                replace: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.replaced.as_deref(), Some("Old"));
        assert!(result.safety_backup.is_some());
        let info = super::elden_ring::read(&live(&fixture)).unwrap();
        assert_eq!(info.slots[1].name.as_deref(), Some("Main"));
    }

    #[test]
    fn a_character_from_another_account_gets_this_account_s_id() {
        let fixture = Fixture::elden_ring(&fake::save(ME, &[]));
        // A friend's save, imported as a snapshot by backing it up in place.
        let friend = fake::save(
            FRIEND,
            &[Character {
                slot: 4,
                name: "Guest",
                level: 60,
                fill: 9,
            }],
        );
        fs::write(fixture.save_dir.join("ER0000.sl2"), &friend).unwrap();
        let ctx = fixture.ctx();
        let snapshot = api::backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "elden-ring".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        fs::write(fixture.save_dir.join("ER0000.sl2"), fake::save(ME, &[])).unwrap();

        let result = api::copy_character(
            &ctx,
            &CopyCharacterRequest {
                game_slug: "elden-ring".into(),
                from_snapshot: Some(snapshot),
                from_slot: 5,
                to_slot: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            result.steam_id_changed,
            Some((FRIEND.to_string(), ME.to_string()))
        );
        let bytes = live(&fixture);
        assert_eq!(fake::id_in_slot(&bytes, 0), ME);
        assert_eq!(super::elden_ring::read(&bytes).unwrap().steam_id64, ME);
    }

    #[test]
    fn the_configured_steam_account_is_read_and_written() {
        let runner = |name| Character {
            slot: 0,
            name,
            level: 1,
            fill: 7,
        };
        let fixture = Fixture::elden_ring(&fake::save(ME, &[runner("Mine")]));
        let first = live(&fixture);
        let second_dir = fixture.save_dir.with_file_name(FRIEND.to_string());
        fs::create_dir_all(&second_dir).unwrap();
        fs::write(
            second_dir.join("ER0000.sl2"),
            fake::save(FRIEND, &[runner("Second")]),
        )
        .unwrap();

        for (account, name) in [(ME, "Mine"), (FRIEND, "Second")] {
            fixture.write_config(&format!("[steam_ids]\nelden-ring = \"{account}\"\n"));
            let listed = api::list_characters(
                &fixture.ctx(),
                &CharactersRequest {
                    game_slug: "elden-ring".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(listed.steam_id64, account.to_string());
            assert_eq!(names(&listed)[0].as_deref(), Some(name));
        }

        // The second account is still the configured one.
        let copied = api::copy_character(
            &fixture.ctx(),
            &CopyCharacterRequest {
                game_slug: "elden-ring".into(),
                from_slot: 1,
                to_slot: 2,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(copied.name.as_deref(), Some("Second"));
        assert!(
            copied.save_dir.ends_with(&FRIEND.to_string()),
            "{}",
            copied.save_dir
        );
        let second = fs::read(second_dir.join("ER0000.sl2")).unwrap();
        let second = super::elden_ring::read(&second).unwrap();
        assert_eq!(second.slots[1].name.as_deref(), Some("Second"));
        assert_eq!(live(&fixture), first);
    }

    fn back_up(fixture: &Fixture, location: Option<&str>) -> SnapshotMetadata {
        api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "elden-ring".into(),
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
        let first = back_up(&fixture, None);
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
        let second = back_up(&fixture, None);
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
        let typed = back_up(&fixture, Some(" Margit, again "));
        assert_eq!(
            located(&typed),
            (Some("Margit, again"), Some(LocationSource::Player))
        );

        // Changing a detected location makes it the player's.
        let detected = back_up(&fixture, None);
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
        let metadata = back_up(&fixture, None);
        assert_eq!(metadata.files.len(), 3);
        assert_eq!(located(&metadata), (None, None));
    }

    #[test]
    fn a_seamless_co_op_save_is_read_when_it_is_the_one_played() {
        let before = fake::fixture("played-before.sl2");
        let fixture = Fixture::elden_ring(&before);
        let co2 = fixture.save_dir.join("ER0000.co2");
        fs::write(&co2, &before).unwrap();
        // Both new: the vanilla save comes first.
        assert_eq!(
            back_up(&fixture, None).location.as_deref(),
            Some("Roundtable Hold")
        );
        // Only the co-op save changed: it's the one being played.
        fs::write(&co2, fake::fixture("played-after.sl2")).unwrap();
        assert_eq!(
            back_up(&fixture, None).location.as_deref(),
            Some("Limgrave")
        );
    }

    #[test]
    fn games_without_a_character_format_get_no_location() {
        let fixture = Fixture::ds3();
        let metadata = api::backup_game(
            &fixture.ctx(),
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .metadata
        .unwrap();
        assert_eq!(located(&metadata), (None, None));
    }

    #[test]
    fn refused_while_running_or_for_unsupported_games() {
        let fixture = Fixture::elden_ring(&fake::save(
            ME,
            &[Character {
                slot: 0,
                name: "Main",
                level: 150,
                fill: 3,
            }],
        ));
        let before = live(&fixture);
        let request = CopyCharacterRequest {
            game_slug: "elden-ring".into(),
            from_slot: 1,
            to_slot: 2,
            ..Default::default()
        };
        let error =
            api::copy_character(&fixture.ctx_running("eldenring.exe"), &request).unwrap_err();
        assert!(format!("{error:#}").contains("close the game"), "{error:#}");
        assert_eq!(live(&fixture), before);
        assert!(
            api::copy_character(
                &fixture.ctx(),
                &CopyCharacterRequest {
                    to_slot: 11,
                    ..request
                }
            )
            .is_err()
        );

        let ds3 = Fixture::ds3();
        let error = api::list_characters(
            &ds3.ctx(),
            &CharactersRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("isn't supported"),
            "{error:#}"
        );
    }
}
