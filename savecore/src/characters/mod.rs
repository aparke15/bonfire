//! Moving characters between saves, for games whose manifest names a
//! [`CharacterFormat`]. Characters come from the live save or any snapshot
//! and go into a slot of the live save, with the game closed and a safety
//! snapshot taken first.

pub mod elden_ring;
pub(crate) mod layout;

use crate::{
    CharacterFormat, archive,
    context::{Context, Game},
    detect::{self, summary::SLOT_COUNT},
    process, restore, save_files,
    snapshot::SnapshotKind,
    stable,
    store::LockedSnapshotStore,
    take::{self, Details, SaveReading, Source, Taken},
    types::*,
};
use anyhow::{Context as _, bail};
use camino::Utf8Path;
use glob::Pattern;
use layout::SaveLayout;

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

/// Where `format`'s saves keep their characters.
fn layout(format: CharacterFormat) -> &'static SaveLayout {
    match format {
        CharacterFormat::EldenRing => &elden_ring::LAYOUT,
        CharacterFormat::Sekiro => &detect::sekiro::SAVE,
        CharacterFormat::Ds1r => &detect::ds1r::SAVE,
        CharacterFormat::Ds2 => &detect::ds2::SAVE,
        CharacterFormat::Ds2Sotfs => &detect::ds2::SOTFS_SAVE,
        CharacterFormat::Ds3 => &detect::ds3::SAVE,
    }
}

/// The save files that hold characters, of `names`.
fn character_files<'a>(
    format: CharacterFormat,
    names: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let extensions = layout(format).extensions;
    names
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            extensions
                .iter()
                .any(|extension| lower.ends_with(extension))
        })
        .map(str::to_string)
        .collect()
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

/// The account `bytes` belongs to, when the game records it, and its slots.
fn read_slots(
    format: CharacterFormat,
    bytes: &[u8],
) -> anyhow::Result<(Option<u64>, Vec<CharacterSlot>)> {
    let info = layout(format).read(bytes)?;
    let slots = info
        .slots
        .into_iter()
        .map(|slot| CharacterSlot {
            slot: slot.index + 1,
            active: slot.active,
            name: slot.name,
            level: slot.level,
            seconds_played: slot.seconds_played,
            place: slot.place.map(str::to_string),
            checksum_ok: slot.checksum_ok,
        })
        .collect();
    Ok((info.steam_id64, slots))
}

/// Reads the live save (see [`take::read_save`]): every save file, ready
/// for the safety snapshot a copy takes.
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

/// A character file read from the live save, for listing.
struct FromLive {
    dir: String,
    files: Vec<String>,
    file: String,
    bytes: Vec<u8>,
}

/// `wanted`, or the main character file, of the live save. Only that file
/// is read, once it has stopped changing (see [`crate::stable`]): listing
/// needs nothing else, so the other save files aren't read or hashed and
/// running games aren't looked for. A copy reads the whole save instead
/// ([`read_live`]).
fn live_file(
    ctx: &Context,
    game: &Game<'_>,
    format: CharacterFormat,
    steam_id64: Option<&str>,
    wanted: Option<&str>,
) -> anyhow::Result<FromLive> {
    let (source, _) = take::resolve_source(ctx, game, steam_id64)?;
    let dir = Utf8Path::new(&source.path);
    let patterns = &game.manifest.patterns;
    let names = save_files::list_save_files(dir, patterns)?;
    if names.is_empty() {
        bail!("no save files matching {} in {dir}", patterns.join(", "));
    }
    let files = character_files(format, names.iter().map(String::as_str));
    let file = pick_file(&files, wanted)?;
    // Patterns match file names, so this one matches `file` and nothing
    // else, but a file of the same name in a subfolder.
    let name = file.rsplit('/').next().unwrap_or(&file);
    let read = stable::read_save_files(dir, &[Pattern::escape(name)], ctx.stable_read())?;
    let bytes = read
        .contents
        .into_iter()
        .find(|(path, _)| *path == file)
        .map(|(_, bytes)| bytes)
        .context("the save file disappeared while reading")?;
    Ok(FromLive {
        dir: source.path,
        files,
        file,
        bytes,
    })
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
            let found = live_file(
                ctx,
                &game,
                format,
                request.steam_id64.as_deref(),
                request.file.as_deref(),
            )?;
            (None, found.dir, found.files, found.file, found.bytes)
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
        steam_id64: steam_id64.map(|id| id.to_string()),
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
        if !(1..=SLOT_COUNT).contains(&slot) {
            bail!("slot {slot} doesn't exist (slots are 1 to {SLOT_COUNT})");
        }
    }
    if !process::activity_warnings(game.manifest, ctx.processes())?.is_empty() {
        bail!(
            "{} is running; close the game before moving characters",
            game.manifest.name
        );
    }

    let mut live = read_live(ctx, game, request.steam_id64.as_deref())?;
    let live_files = live_files(format, &live);

    let (source_file, source) = match &request.from_snapshot {
        Some(reference) => {
            let found = snapshot_file(ctx, &slug, reference, format, request.from_file.as_deref())?;
            live = live.sparing(&found.id);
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

    let report = layout(format).copy_character(
        &source,
        request.from_slot - 1,
        &mut target,
        request.to_slot - 1,
    )?;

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
    use crate::{api, test_support::Fixture, types::*};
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
        assert_eq!(from_snapshot.steam_id64, Some(ME.to_string()));
        assert_eq!(names(&from_snapshot)[0].as_deref(), Some("Runner"));
        assert_eq!(from_snapshot.slots[0].label(), "Runner, level 1");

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
            assert_eq!(listed.steam_id64, Some(account.to_string()));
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

    #[test]
    fn a_copy_keeps_its_safety_snapshot_and_its_source_when_the_clock_went_back() {
        let character = |name| Character {
            slot: 0,
            name,
            level: 1,
            fill: 7,
        };
        let fixture = Fixture::elden_ring(&fake::save(ME, &[character("Runner")]));
        fixture.write_config("[retention]\nsafety = 1\n");
        let copy = |from_snapshot| {
            fixture.clock.advance(chrono::Duration::seconds(60));
            let request = CopyCharacterRequest {
                game_slug: "elden-ring".into(),
                from_snapshot,
                from_slot: 1,
                to_slot: 2,
                replace: true,
                ..Default::default()
            };
            api::copy_character(&fixture.ctx(), &request).unwrap()
        };
        let source = copy(None).safety_backup.unwrap();
        fixture.clock.advance(chrono::Duration::days(-30));
        fs::write(
            fixture.save_dir.join("ER0000.sl2"),
            fake::save(ME, &[character("Main")]),
        )
        .unwrap();

        let copied = copy(Some(source.clone()));

        let safety = copied.safety_backup.unwrap();
        assert_eq!(copied.pruned, [""; 0]);
        for id in [&source, &safety] {
            assert!(fixture.backup_root.join(id).exists(), "{id} is gone");
        }
    }

    #[test]
    fn lists_and_copies_within_a_seamless_co_op_save() {
        let fixture = Fixture::elden_ring(&fake::save(ME, &[]));
        let co_op = fixture.save_dir.join("ER0000.co2");
        let partner = Character {
            slot: 0,
            name: "Partner",
            level: 30,
            fill: 5,
        };
        fs::write(&co_op, fake::save(ME, &[partner])).unwrap();
        let ctx = fixture.ctx();
        let listed = api::list_characters(
            &ctx,
            &CharactersRequest {
                game_slug: "elden-ring".into(),
                file: Some("ER0000.co2".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let mut files = listed.files.clone();
        files.sort();
        assert_eq!(files, ["ER0000.co2", "ER0000.sl2"]);
        assert_eq!(names(&listed)[0].as_deref(), Some("Partner"));

        let result = api::copy_character(
            &ctx,
            &CopyCharacterRequest {
                game_slug: "elden-ring".into(),
                from_file: Some("ER0000.co2".into()),
                from_slot: 1,
                to_slot: 2,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.file, "ER0000.co2");
        let info = super::elden_ring::read(&fs::read(&co_op).unwrap()).unwrap();
        assert_eq!(info.slots[1].name.as_deref(), Some("Partner"));
        assert_eq!(live(&fixture), fake::save(ME, &[]));
    }

    #[test]
    fn moves_sekiro_characters_listed_by_place_and_play_time() {
        use crate::detect::sekiro::fake::{self as sekiro, Character as Shinobi};
        let fixture = Fixture::sekiro(&sekiro::save(&[Shinobi {
            slot: 0,
            seconds_played: 3 * 3600 + 5 * 60 + 59,
            place_id: 1100,
        }]));
        // The game's backup copy, which Bonfire leaves alone.
        let backup = fixture.save_dir.join("S0000.sl2.bak");
        fs::write(&backup, sekiro::save(&[])).unwrap();
        let ctx = fixture.ctx();
        let list = CharactersRequest {
            game_slug: "sekiro".into(),
            ..Default::default()
        };
        let listed = api::list_characters(&ctx, &list).unwrap();
        assert_eq!(listed.files, ["S0000.sl2"]);
        assert_eq!(listed.steam_id64, Some(sekiro::ME.to_string()));
        let first = &listed.slots[0];
        assert_eq!((first.name.as_deref(), first.level), (None, None));
        assert_eq!(first.label(), "Ashina Outskirts, 3 h 05 min played");

        let request = CopyCharacterRequest {
            game_slug: "sekiro".into(),
            from_slot: 1,
            to_slot: 3,
            ..Default::default()
        };
        let error = api::copy_character(&fixture.ctx_running("sekiro.exe"), &request).unwrap_err();
        assert!(format!("{error:#}").contains("close the game"), "{error:#}");
        let result = api::copy_character(&ctx, &request).unwrap();
        assert_eq!((result.file.as_str(), result.name), ("S0000.sl2", None));
        assert!(result.safety_backup.is_some());
        let now = api::list_characters(&ctx, &list).unwrap();
        assert!(now.slots[2].active && now.slots[2].checksum_ok);
        assert_eq!(now.slots[2].label(), "Ashina Outskirts, 3 h 05 min played");
        assert_eq!(fs::read(&backup).unwrap(), sekiro::save(&[]));
    }

    #[test]
    fn moves_dark_souls_remastered_characters_whose_saves_record_no_account() {
        use crate::detect::ds1r::fake::{self as ds1r, Character as Undead};
        let fixture = Fixture::ds1r(&ds1r::save(&[Undead {
            slot: 0,
            seconds_played: 3_725,
            place_id: 1010,
            name: "Knight",
            level: 21,
        }]));
        // The game's backup copy, which Bonfire leaves alone.
        let backup = fixture.save_dir.join("DRAKS0005.sl2.bak");
        fs::write(&backup, ds1r::save(&[])).unwrap();
        let ctx = fixture.ctx();
        let list = CharactersRequest {
            game_slug: "ds1r".into(),
            ..Default::default()
        };
        let listed = api::list_characters(&ctx, &list).unwrap();
        assert_eq!(listed.files, ["DRAKS0005.sl2"]);
        assert_eq!(listed.steam_id64, None);
        assert_eq!(listed.slots[0].label(), "Knight, level 21");
        assert_eq!(listed.slots[0].place.as_deref(), Some("Undead Burg"));

        let request = CopyCharacterRequest {
            game_slug: "ds1r".into(),
            from_slot: 1,
            to_slot: 3,
            ..Default::default()
        };
        let running = fixture.ctx_running("DarkSoulsRemastered.exe");
        let error = api::copy_character(&running, &request).unwrap_err();
        assert!(format!("{error:#}").contains("close the game"), "{error:#}");
        let result = api::copy_character(&ctx, &request).unwrap();
        assert_eq!(result.name.as_deref(), Some("Knight"));
        assert_eq!(result.steam_id_changed, None);
        assert!(result.safety_backup.is_some());
        let now = api::list_characters(&ctx, &list).unwrap();
        assert!(now.slots[2].active && now.slots[2].checksum_ok);
        assert_eq!(now.slots[2].label(), "Knight, level 21");
        assert_eq!(fs::read(&backup).unwrap(), ds1r::save(&[]));
    }

    #[test]
    fn moves_dark_souls_ii_characters_in_either_release() {
        use crate::detect::ds2::fake::{self as ds2, Character as Bearer};
        let releases = [
            (
                Fixture::ds2 as fn(&[u8]) -> Fixture,
                "ds2",
                "DARKSII0000.sl2",
                ds2::ORIGINAL,
            ),
            (
                Fixture::ds2_sotfs,
                "ds2-sotfs",
                "DS2SOFS0000.sl2",
                ds2::SOTFS,
            ),
        ];
        for (fixture, game, main, key) in releases {
            let fixture = fixture(&ds2::save(
                key,
                &[Bearer {
                    slot: 0,
                    seconds_played: 3_725,
                    place_id: 10_040_000,
                    name: "Bearer",
                    level: 12,
                }],
            ));
            // The game's backup copy, which Bonfire leaves alone.
            let backup = fixture.save_dir.join(format!("{main}.bak"));
            fs::write(&backup, ds2::save(key, &[])).unwrap();
            let ctx = fixture.ctx();
            let list = CharactersRequest {
                game_slug: game.into(),
                ..Default::default()
            };
            let listed = api::list_characters(&ctx, &list).unwrap();
            assert_eq!(listed.files, [main], "{game}");
            assert_eq!(listed.steam_id64, None);
            assert_eq!(listed.slots[0].label(), "Bearer, level 12");
            assert_eq!(listed.slots[0].place.as_deref(), Some("Majula"));

            let request = CopyCharacterRequest {
                game_slug: game.into(),
                from_slot: 1,
                to_slot: 3,
                ..Default::default()
            };
            let running = fixture.ctx_running("DarkSoulsII.exe");
            let error = api::copy_character(&running, &request).unwrap_err();
            assert!(format!("{error:#}").contains("close the game"), "{error:#}");
            let result = api::copy_character(&ctx, &request).unwrap();
            assert_eq!(result.file, main);
            assert_eq!(result.name.as_deref(), Some("Bearer"));
            assert!(result.safety_backup.is_some());
            let now = api::list_characters(&ctx, &list).unwrap();
            assert!(now.slots[2].active && now.slots[2].checksum_ok);
            assert_eq!(now.slots[2].label(), "Bearer, level 12");
            assert_eq!(fs::read(&backup).unwrap(), ds2::save(key, &[]));
        }
    }

    #[test]
    fn moves_dark_souls_iii_characters_from_another_account_into_a_co_op_save() {
        use crate::detect::ds3::fake::{self as ds3, Character as Ashen};
        let fixture = Fixture::ds3();
        let co_op = fixture.save_dir.join("DS30000.co2");
        fs::write(&co_op, ds3::save(&[])).unwrap();
        // A friend's save, imported as a snapshot by backing it up in place.
        let friend = ds3::account_save(
            FRIEND,
            &[Ashen {
                slot: 4,
                seconds_played: 3_725,
                place_id: 4005,
                name: "Guest",
                level: 88,
            }],
        );
        fs::write(fixture.save_file(), &friend).unwrap();
        let ctx = fixture.ctx();
        let list = CharactersRequest {
            game_slug: "ds3".into(),
            ..Default::default()
        };
        let listed = api::list_characters(&ctx, &list).unwrap();
        assert_eq!(listed.file, "DS30000.sl2");
        let mut files = listed.files.clone();
        files.sort();
        assert_eq!(files, ["DS30000.co2", "DS30000.sl2"]);
        assert_eq!(listed.steam_id64, Some(FRIEND.to_string()));
        assert_eq!(listed.slots[4].label(), "Guest, level 88");
        let snapshot = api::backup_game(
            &ctx,
            &BackupRequest {
                game_slug: "ds3".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .snapshot_id
        .unwrap();
        fs::write(fixture.save_file(), ds3::save(&[])).unwrap();

        let result = api::copy_character(
            &ctx,
            &CopyCharacterRequest {
                game_slug: "ds3".into(),
                from_snapshot: Some(snapshot),
                from_slot: 5,
                to_file: Some("DS30000.co2".into()),
                to_slot: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.file, "DS30000.co2");
        assert_eq!(
            result.steam_id_changed,
            Some((FRIEND.to_string(), ME.to_string()))
        );
        let now = api::list_characters(
            &ctx,
            &CharactersRequest {
                file: Some("DS30000.co2".into()),
                ..list
            },
        )
        .unwrap();
        assert_eq!(now.steam_id64, Some(ME.to_string()));
        assert!(now.slots[0].active && now.slots[0].checksum_ok);
        assert_eq!(now.slots[0].label(), "Guest, level 88");
        let id = &ds3::slot(&fs::read(&co_op).unwrap(), 0)[ds3::ID_IN_SLOT..][..8];
        assert_eq!(id, ME.to_le_bytes());
        assert_eq!(fs::read(fixture.save_file()).unwrap(), ds3::save(&[]));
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

        // Listing only reads, so it doesn't wait for the game to close.
        let listed = api::list_characters(
            &fixture.ctx_running("eldenring.exe"),
            &CharactersRequest {
                game_slug: "elden-ring".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(names(&listed)[0].as_deref(), Some("Main"));

        let error = api::list_characters(
            &fixture.ctx(),
            &CharactersRequest {
                game_slug: "lies-of-p".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("isn't supported"),
            "{error:#}"
        );
    }

    #[test]
    fn listing_reads_only_the_listed_file_once_it_has_settled() {
        use crate::stable::StableReadPolicy;
        use std::time::{Duration, Instant};
        let runner = fake::save(
            ME,
            &[Character {
                slot: 0,
                name: "Runner",
                level: 1,
                fill: 7,
            }],
        );
        let fixture = Fixture::elden_ring(&runner);
        // The game's backup copy, caught between being truncated and
        // written: a read of every save file waits out the timeout for it.
        fs::write(fixture.save_dir.join("ER0000.sl2.bak"), b"").unwrap();
        let patient = StableReadPolicy {
            retry_delay: Duration::from_millis(1),
            timeout: Duration::from_secs(30),
        };
        let list = CharactersRequest {
            game_slug: "elden-ring".into(),
            ..Default::default()
        };
        let ctx = fixture.ctx().with_stable_read(patient);
        let started = Instant::now();
        let listed = api::list_characters(&ctx, &list).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(listed.files, ["ER0000.sl2"]);
        assert_eq!(names(&listed)[0].as_deref(), Some("Runner"));

        // The listed file itself, truncated, is read only once written.
        // The whole save is staged under a name no pattern matches and
        // renamed over it, so a read sees the empty file or the full save,
        // never part of it, and the empty one isn't accepted before the
        // timeout.
        let save = fixture.save_dir.join("ER0000.sl2");
        fs::write(&save, b"").unwrap();
        let staged = fixture.save_dir.join("next-save.tmp");
        fs::write(&staged, &runner).unwrap();
        let listed = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                // Windows can refuse the rename while the list has the
                // file open.
                let mut tries = 0;
                while let Err(error) = fs::rename(&staged, &save) {
                    tries += 1;
                    assert!(tries < 1000, "couldn't rename the staged save: {error}");
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            api::list_characters(&ctx, &list).unwrap()
        });
        assert_eq!(names(&listed)[0].as_deref(), Some("Runner"));
    }

    #[test]
    fn lists_a_file_in_a_subfolder_or_named_like_a_pattern() {
        let fixture = Fixture::elden_ring(&fake::save(ME, &[]));
        let named = |name| {
            fake::save(
                ME,
                &[Character {
                    slot: 0,
                    name,
                    level: 1,
                    fill: 7,
                }],
            )
        };
        let old = fixture.save_dir.join("old");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("ER0000.sl2"), named("Old")).unwrap();
        fs::write(fixture.save_dir.join("ER0000 [copy].sl2"), named("Copy")).unwrap();
        let ctx = fixture.ctx();
        let list = |file: &str| {
            api::list_characters(
                &ctx,
                &CharactersRequest {
                    game_slug: "elden-ring".into(),
                    file: Some(file.into()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let listed = list("old/ER0000.sl2");
        assert_eq!(
            listed.files,
            ["ER0000 [copy].sl2", "ER0000.sl2", "old/ER0000.sl2"]
        );
        assert_eq!(names(&listed)[0].as_deref(), Some("Old"));
        assert_eq!(names(&list("ER0000.sl2"))[0], None);
        assert_eq!(
            names(&list("ER0000 [copy].sl2"))[0].as_deref(),
            Some("Copy")
        );
    }
}
