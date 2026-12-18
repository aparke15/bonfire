# Can Bonfire detect locations for the other games?

Spike, 2026-12-18. It follows [elden-ring-save-location.md](elden-ring-save-location.md), which led to Elden Ring's detected locations (#57, #58, #89, #90).

Tags: **[V]** = verified on real saves and the installed game's own text. **[I]** = my inference, not checked.

## How this was checked

- **Saves:** the owner's live saves and Bonfire snapshots, read-only, from copies:

  | Game | Snapshots |
  | --- | --- |
  | DS1R | 16 (from Nov 30 to Dec 18) |
  | DS2 | 2 |
  | DS2 SotFS | 2 |
  | DS3 | 4 |
  | Sekiro | 5 |
  | Lies of P | 2 |

- **Text:** each game's English text, from its install.
- **Code:** throwaway Python scripts. Nothing was written to a save or game file, and no code or data was copied from another save tool.
- **Privacy:** characters are referred to by slot. No Steam IDs or names are included.

Not covered:
- **AC6:** not installed, and there are no saves.
- **Nightreign:** only an old live save, and the game isn't installed.

## Summary

| Game | Location in the save | Names from | Names | Verified | Effort |
| --- | --- | --- | --- | --- | --- |
| DS3 | Profile summary place ID, as in Elden Ring | PlaceName FMG | 63 | ✅ Changes between snapshots | Low; needs AES |
| DS1R | Profile summary place ID, 2 bytes later than Elden Ring | `Place_name_.fmg` | 53 | ✅ Follows one character through 16 snapshots | Low; needs AES |
| Sekiro | Profile summary place ID, as in Elden Ring | PlaceName FMG | 11 (coarse areas) | ✅ Read; no change seen | Lowest; no encryption |
| DS2, DS2 SotFS | Profile summary map number, which keys MapName | `mapname.fmg` | 54 | ✅ Changes between snapshots | Low-medium; needs AES and its own layout |
| Lies of P | `LatestLocationName`, an internal level name (GVAS) | No readable text: the paks are encrypted | — | ⚠️ Field found; no names | Medium; needs a name table |
| Nightreign | No lasting location: each expedition starts at Roundtable Hold | — | — | Not checked | Probably not worth it |
| AC6 | Missions, not places | — | — | Not checked | Probably not worth it |

DS3, DS1R and Sekiro save the load menu's place the same way Elden Ring does, so most of Elden Ring's detection carries over:
- A table of profile summaries in the menu entry.
- In each summary, a place-name ID right after the map ID.
- Play time that tells which character was played.

DS2 has the same idea in a different layout.

## Save containers [V]

Every FromSoftware save here is a BND4 of `USER_DATA0NN` entries with 0x20-byte file headers: data offset at +0x10, name offset at +0x14.

- **Sekiro and Elden Ring:** each entry is a 16-byte MD5 followed by the data.
- **DS1R, DS2, DS2 SotFS and DS3:** each entry is a 16-byte MD5 of the rest, a 16-byte IV, then AES-128-CBC ciphertext.
  - The decrypted data starts with its own length, which shows the key is right.
  - The MD5 covers the ciphertext, so it can't confirm the key.

The keys below decrypt the owner's saves. They're published by community save tools, but I didn't confirm which tool first published which key. Before embedding them, check them against the sources and their licenses: candidates are jtesta/souls_givifier, mi5hmash/SL2Bonfire and atvaark/bindertool. Bonfire would have to carry these keys in `savecore` to read saves at run time; the archive keys can stay out of the repo, as they do for Elden Ring.

| Game | Save key (AES-128) |
| --- | --- |
| DS3 | `FD464D695E69A39A10E319A7ACE8B7FA` |
| DS1R | `0123456789ABCDEFFEDCBA9876543210` |
| DS2 SotFS | `599F9B699640A55236EE2D70835EC744` |
| DS2 | `B7FD463E4A9C1102DF1739E5F3B2A50F` |

Only the menu entry needs decrypting, and it's at most 400 KB, not the whole 4–9 MB save.

## Per game

Offsets are into the decrypted entry. `N` is the start of a slot's name, which is UTF-16 with 16 characters and a terminator. The in-use flags are 10 bytes, one per slot.

### Dark Souls III [V]

The menu entry is `USER_DATA010`:
- In-use flags at `0x1098`.
- `N = 0x10A2 + slot × 0x22A`. The 0x22A step is the gap between the 10 `FACE` blocks at `N + 0x3A`. The save has only one character, so no second summary confirmed the step.

| Offset | Field |
| --- | --- |
| N + 0x22 | level, u32 |
| N + 0x26 | seconds played, u32 |
| N + 0x2E | map ID, 4 bytes, `mAA_BB` from bytes 3 and 2 |
| N + 0x32 | **PlaceName ID**, u32 |

This is Elden Ring's layout. Only the summary size differs: 0x22A against 0x24C.

| Snapshot | Play time | Map | Place ID |
| --- | --- | --- | --- |
| quick, Nov 30 | 41h30m55s | `m51_00` | 5100 The Ringed City |
| safety | 41h32m12s | `m40_00` | 4005 Firelink Shrine |
| quick | 41h30m55s | `m51_00` | 5100 The Ringed City |
| safety | 41h31m21s | `m40_00` | 4005 Firelink Shrine |

The quick snapshot and the safety snapshot taken before restoring it differ in both place and play time, so the field follows the character.

**Names:** `地名.fmg`, `地名_dlc1.fmg` and `地名_dlc2.fmg` (PlaceName) in `msg/engus/item_dlc2.msgbnd.dcx`. That's 88 entries, 63 of them named, with IDs from 1000 to 5400.
- On a stock install the file is in `Data1.bdt`. It opens with Smithbox's `DarkSouls3Keys["Data1"]` and is zlib-compressed (DCX `DFLT`), so Oodle isn't needed.
- The owner's install was unpacked with UXM and also has the file loose.

### Dark Souls Remastered [V]

The menu entry is `USER_DATA010`:
- In-use flags at `0xB4`.
- `N = 0xC4 + slot × 0x190`. This was confirmed by six characters.

The fields are Elden Ring's, but 2 bytes later:

| Offset | Field |
| --- | --- |
| N + 0x24 | level, u32 |
| N + 0x28 | seconds played, u32 |
| N + 0x30 | map ID (`m10_02` and so on) |
| N + 0x34 | **Place_name ID**, u32 |

Across 16 snapshots, one new character's place goes:
1. Northern Undead Asylum (1810, `m18_01`) at 0h00m
2. Undead Burg (1010, `m10_01`)
3. Darkroot Basin (1201, `m16_00`)
4. Undead Burg
5. Firelink Shrine (1020, `m10_02`)

Today's safety snapshots switch between Undead Burg and Firelink Shrine as quicksaves are restored. In all but one pair of snapshots, only the played character's play time changed, so Elden Ring's `played_slot` rule works here too. The exception: when the new character was created, another character's play time went *back* 22 seconds, from an older save being restored in between. The new character is at 0 seconds before and after, so the rule now counts a slot that's newly in use as changed, and two changes give no location.

A place ID can sit on a map named for another area: Darkroot Basin is on `m16_00`. That doesn't matter, because the name comes from the place ID, which is what the load menu shows.

**Names:** `Place_name_.fmg` in `msg/ENGLISH/item.msgbnd.dcx`. That's 85 entries, 53 of them named. The file is loose in the install, has no encryption and is zlib-compressed. The binder is BND3.

### Sekiro [V]

The menu entry is `USER_DATA010`, which isn't encrypted:
- In-use flags at `0xD4`.
- `N = 0xE2 + slot × 0x218`. This was confirmed by two characters and 10 `FACE` blocks. Characters have no typed name, so the name field is empty.

The fields are at Elden Ring's offsets: seconds played at +0x26, map at +0x2E and **PlaceName ID at +0x32**.

Both characters are at 1100, Ashina Outskirts (`m11_00`), in every snapshot and in the live save. Play time changes between snapshots, but the place doesn't.

**Names:** `地名.fmg` in `msg/engus/item.msgbnd.dcx`, inside `Data1.bdt`. It opens with Smithbox's `SekiroKeys["Data1"]` and is Oodle-compressed (`KRAK`); the game ships `oo2core_6_win64.dll`.
- There are only **11 names**, at area level: Ashina Outskirts, Ashina Reservoir, Senpou Temple, Mt. Kongo, and so on.
- **[I]** A finer location would need the last Sculptor's Idol, like Elden Ring's last grace. I didn't look for it.

### Dark Souls II and Scholar of the First Sin [V]

The layout differs from the other games. The summaries are in `USER_DATA000`:
- `N = 0x50A + slot × 0x1F0`. This was confirmed by the original release's second slot.

| Offset | Field |
| --- | --- |
| N + 0x42 | seconds played, u32 |
| N + 0x46 | **MapName ID**, u32 |

The map ID is stored as a decimal map number: 10040000 is `m10_04_00_00`. It is also the key in the game's `mapname.fmg`:

| Save | Map ID | Name |
| --- | --- | --- |
| DS2 | 10040000 | Majula |
| DS2, second slot (unnamed, 0h00m) | 10020000 | Things Betwixt |
| SotFS, quick snapshot (34h42m) | 10040000 | Majula |
| SotFS, safety snapshot | 10020000 | Things Betwixt |
| SotFS, live save from Dec 11 (53h29m) | 10150000 | Aldia's Keep |

**Names:** `/menu/text/english/mapname.fmg` in `GameDataEbl.bdt`. That's 54 names.
- The BHD5 is RSA-encrypted with `GameDataKeyCode.pem`, which ships next to it. Nothing from Smithbox is needed.
- File headers are 32 bytes, and paths are hashed with 32-bit, ×37 hashes.
- `bonfirename.fmg` in the same folder has 87 bonfire names, for a later "area — bonfire", as Elden Ring has.
- Both releases' `mapname.fmg` are the same, byte for byte.

Still unknown:
- **In-use flag:** where DS2's is. The second slot has no name but has a map and play time. Until it's found, a slot with a map counts as in use. A lead: the u16 4 bytes before each slot's name is 1 for all three characters seen and 0 for the 17 empty slots.
- **Level:** whether the u16 at +0x4A is the level.

### Lies of P [V, partly]

Saves are Unreal GVAS and aren't encrypted. `SaveData-1_Character_<n>.sav` has these properties:
- `LatestLocationName`, such as `LD_Hotel_I_Main`
- `LatestPersistentLevelName`, such as `LV_Zone_C_P`
- `LatestTransform`, the character's position

They're internal level names, not display names. Both snapshots are at Hotel Krat, so no change was seen.

The game's text is in its `.pak` files, which have encrypted indexes (pak version 11). Bonfire would need either:
- a published AES key for the paks, with tooling to read `.locres`, or
- a hand-written table from level names to display names, built from saves in each area.

I didn't find a last-Stargazer field.

### Nightreign and AC6 [I]

- **Nightreign:** expeditions start and end at Roundtable Hold, and the save keeps no lasting place in the world, so a location would always say the same thing.
- **AC6:** progress is by chapter and mission. A mission name could be a "location", but that's a different feature.

Neither was checked on bytes.

## What it would take

1. **A switch for location detection that doesn't depend on moving characters.**
   - Detection runs only for manifests with `characters` (`take.rs` `detected_location`), and only Elden Ring has it.
   - A separate manifest key would turn detection on without moving characters, for example `"locations": "ds3"`.
   - This is a design choice for the owner; it may deserve an ADR.
2. **One profile-summary reader, driven by a layout table:** menu entry, encryption key, flags offset, first name offset, step, and the play-time, map and place offsets. It would cover Elden Ring, DS3, DS1R and Sekiro, with DS2 as a variant. `played_slot` and the "no location on any doubt" rule can be reused.
3. **AES-128-CBC** for DS1R, DS2 and DS3: the RustCrypto `aes` and `cbc` crates, from the same family as the `md-5` and `sha2` already in use.
4. **Name tables generated from the game's text,** as `places.rs` is: one small table per game, with fewer than 100 rows. The script can share `elden-ring-graces.py`'s DCX, BND and FMG code:
   - DS3: `Data1`, Smithbox key, zlib
   - DS1R: loose files
   - Sekiro: `Data1`, Smithbox key, Oodle
   - DS2: `GameDataEbl`, with the shipped `.pem`

Suggested order:
1. **Sekiro:** no encryption, so it proves the new switch and the shared reader with the fewest new parts.
2. **DS3 and DS1R:** add AES. Both are verified on real place changes.
3. **DS2:** its own layout, and the in-use flag to find.
4. **Lies of P:** needs a decision on where names come from.

## Still open

- **Second characters for DS3 and DS2 SotFS:** DS3's summary step comes from `FACE` blocks, and DS2's from the original release's unnamed second slot. A second character on each would confirm them.
- **Sekiro:** a save from an area other than Ashina Outskirts, to see the place change.
- **Where the save keys came from,** and their licenses, before they go in `savecore`.
- **DS2:** the in-use flag and level offsets, and whether the original release's `mapname.fmg` matches SotFS's.
- **Last bonfire or idol:** for DS1R, DS2, DS3 and Sekiro, as Elden Ring has the last grace. Not looked for.
- **Lies of P:** the paks' AES key and how to read `.locres`, or the owner's saves from more areas for a hand-made table.
