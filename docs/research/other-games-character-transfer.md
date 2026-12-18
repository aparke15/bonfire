# Can Bonfire move characters for the other games?

Spike, 2026-12-18. It follows [other-games-save-location.md](other-games-save-location.md). Today only Elden Ring can move characters (`savecore/src/characters/`). This spike asks what the same feature needs in each of the other games.

Tags: **[V]** = verified on real saves. **[I]** = my inference, not checked.

Slots are numbered 1 to 10, as the app shows them. Offsets in a menu block count from the start of its data: for encrypted games that's the decrypted data, length field included, as `sl2::decrypt` returns it; for Sekiro it's the data after the MD5. These are the same offsets the location readers use.

## How this was checked

- **Saves:** the save copies from the locations spike, plus Sekiro's live save and 5 snapshots and one Lies of P snapshot. All were read from copies in a scratch folder.
- **What a copy needs,** taken from Elden Ring's `copy_character`:
  1. The slot's data, with its checksum recomputed.
  2. The slot's load-menu summary.
  3. The slot's in-use flag.
  4. For copies between accounts, the account ID inside the slot's data.
  5. The menu block's checksum.
- **Checks:**
  - **Account ID:** searched for in every slot's data in every form: SteamID64, the 32-bit account ID, and both as decimal or hex text in ASCII and UTF-16.
  - **Other per-slot data:** menu blocks were compared between consecutive snapshots, looking for anything outside the summaries that changes with a slot.
  - **Inner checksums:** searched for an MD5 of any prefix of a block, stored inside that block.
  - **Simulated copies:** written to scratch files and read back.
- **Not done:** loading a copied character in the game. Only the owner can check that.
- **Code:** throwaway Python scripts. Nothing was written to a save or a game file, and no code or data was copied from another save tool.
- **Privacy:** characters are referred to by slot. No Steam IDs or names are included.

## Summary

| Game | A slot is | Account ID in slot data | Menu block | Effort |
| --- | --- | --- | --- | --- |
| Sekiro | 1 plain entry | SteamID64, 1–2 times | Plain, like Elden Ring's | Lowest: Elden Ring's copy with other offsets |
| DS1R | 1 encrypted entry | None | Encrypted | Low: adds re-encryption, no ID to rewrite |
| DS3 | 1 encrypted entry | SteamID64, once | Encrypted | Low-medium: also rewrites the ID inside encrypted data |
| DS2, DS2 SotFS | 2 encrypted entries | None | Encrypted; in-use flag inside each summary record | Low-medium: two entries per slot |
| Lies of P | A file per character | None; the account file has it as text | GVAS property tree | High: needs a GVAS writer |
| Nightreign, AC6 | No character slots | — | — | Doesn't apply |

Every FromSoftware game here keeps its characters the same way Elden Ring does:
- 10 fixed-size slots.
- A menu block with a summary and an in-use flag for each slot.
- An MD5 on every entry.

No game showed other per-slot data in the menu block. None had an MD5 of a block's contents stored inside that block, checked on every game's menu block and on slot entries. In every game but Lies of P, a copy is the same few steps with different offsets.

**Simulated copies [V].** These ran on scratch copies of the owner's saves:

| Game | Copy |
| --- | --- |
| DS1R | Slot 1 into empty slot 7, and a snapshot's slot 4 into empty slot 10 |
| DS2 | Slot 2 into slot 5 |
| SotFS | Slot 1 into slot 3 |
| DS3 | Slot 1 into slot 2 |

After each copy, the file read back with these properties:
- The menu block's MD5 matches, and its length field is unchanged.
- The target slot is in use and holds the source's summary.
- Every slot's MD5 still matches.
- The file is the same size as before.

Re-encrypting each menu block unchanged, with its own IV, reproduced the game's bytes exactly. Sekiro wasn't simulated: its copy would be Elden Ring's, with other offsets.

## What a copy does today (Elden Ring)

`characters::copy` runs these steps:
1. Checks that the game is closed.
2. Reads the source (the live save or a snapshot, checked against its recorded hash) and the live save.
3. Refuses an empty or damaged source slot, and a used target slot unless **Replace** is ticked.
4. Takes a safety snapshot.
5. Writes the new file.

Reading the slots and building the new file depend on the game; the rest is shared. `elden_ring::copy_character` builds the file by changing these things:
- The slot's data, with its MD5 recomputed.
- The summary.
- The in-use flag.
- The menu block's MD5.

Between accounts, it also replaces every copy of the source's SteamID64 in the slot's data with the target's. It refuses the copy if it finds none.

## Per game

### Sekiro [V]

- **Slots:** 10 entries from 0x300. Each is an MD5 followed by 0x100000 bytes of data, the same layout as Elden Ring with a smaller slot. Every slot's MD5 matched.
- **Menu block:** `USER_DATA010` at 0xA003A0 (plain).
  - SteamID64 at +0x24.
  - In-use flags at +0xD4.
  - Summaries are 0x218 bytes each, from +0xE2 (`detect/sekiro.rs` already reads them).
  - The summaries don't hold the ID.
- **Account ID in slot data:** every used slot has the SteamID64 at +0x33E54. One slot had a second copy, which moved between snapshots (+0xF3E84, then +0xF3E94). So the copy has to search for it, as Elden Ring's does.
- **Changes outside the summaries:** +0xB0 flips between 0 and 1 from one save to the next. A large block from about +0x2A9C changes wholesale. Neither is one value per slot, so neither looks like per-slot data [I].
- **Listing:** characters have no names, and the summary has no level. The list would show play time and place, which the location reader already provides.

### Dark Souls Remastered [V]

- **Slots:** `USER_DATA000`–`009`, 0x60030 bytes each: an MD5, the IV, then ciphertext of 0x60000 bytes of data. Every slot's MD5 matched.
- **Menu block:** `USER_DATA010`.
  - In-use flags at +0xB4.
  - Summaries are 0x190 bytes each, from +0xC4.
  - In a summary: the level at +0x24 (u32) and the play time at +0x28.
- **Account ID:** nowhere in the file, encrypted or decrypted, in any of the forms above. The save folder's name is the 32-bit account ID; it matches the DS3 folder's SteamID64. A copy between accounts would have nothing to rewrite [I: the game may tie a save to its account some other way].
- **Changes outside the summaries:**
  - +0x49 is the last-played slot, counting from 0: it went from 4 to 5 when slot 6 was made. A copy can leave it alone; it only sets where the menu's cursor starts [I].
  - +0x1068 flips between 0 and 1.
  - From +0x111B, the rest of the block changes wholesale.
  - None of these is per slot.
- **Copy:** take the source entry's bytes as they are, since nothing inside them changes. Then decrypt the menu block, copy the summary, set the flag, encrypt with the block's own IV, and recompute its MD5.

### Dark Souls III [V]

- **Slots:** `USER_DATA000`–`009`, 0xC0030 bytes each. The ciphertext is 0xC0010 bytes: the length, 0xC0000 bytes of data, and 12 bytes of padding. Every slot's MD5 matched.
- **Menu block:** `USER_DATA010`.
  - SteamID64 at +0x8.
  - In-use flags at +0x1098.
  - Summaries are 0x22A bytes each, from +0x10A2.
  - Level at +0x22 of a summary.
- **Account ID in slot data:** the owner's one character has the SteamID64 once, at an odd offset. Its position depends on the data before it, so the copy has to search for it, as in Elden Ring [I].
- **No inner checksum:** no MD5 of any prefix of the slot's or the menu block's data appears inside it.
- **Changes outside the summaries:** +0x264A flips between 0 and 1. From +0x2A91, the rest of the block changes wholesale. Neither is per slot [I].
- **Copy:**
  - **Same account:** the entry's bytes as they are.
  - **Another account:** decrypt the entry, replace the ID, encrypt with the entry's own IV, and recompute the MD5.
  - **Menu block:** as in DS1R.
- **Seamless Co-op's `.co2`:** the same format [I], as it is for location detection.
- **A second character:** the 0x22A step between summaries still rests on one character (#101). Copying slot 1 into slot 2 and loading the game is a quick way to confirm it.

### Dark Souls II and Scholar of the First Sin [V]

Both releases have the same layout. Only the key differs.

- **Slots:** each slot is two entries: `USER_DATA` 1+i for slot i+1 has 0x1B2BC bytes of data, and 11+i has 0x7A8A8. Every empty slot holds the same default data in both entries, and every MD5 matched.
  - `USER_DATA021` (0x100000 bytes in DS2, 0x200000 in SotFS) and `USER_DATA022` (0x33B0) aren't per slot [I].
- **Menu block:** `USER_DATA000`. Each slot has a 0x1F0-byte record from +0x506. In a record:
  - +0x0: a u16 in-use flag, 1 for used and 0 for empty. Checked on every used and empty slot of both releases. This answers #101's in-use question.
  - +0x4: the name. This is the +0x50A that location detection reads.
  - +0x46: the play time.
  - +0x4A: the map ID.
  - +0x4E: very likely the level, as a u16. This is the "N + 0x4A" #101 asked about.
    - It's 1 on a character 22 seconds old and 246 on one with 69 hours played.
    - SotFS's character went from 167 to 206 over 19 more hours.
  - Every used record ends within its 0x1F0 bytes.
- **Account ID:** none in any slot entry, in any form. The menu block keeps the account as 16 hex digits of text at +0x39, the save folder's name. That stays with the target save.
- **Changes outside the summaries:**
  - From +0x2D8 to +0x34D there's leftover memory: pointer-like values and fragments of text. It changes between saves.
  - In one early snapshot, the same kind of junk ran from the empty slot 10's record to the end of the block.
  - Neither is per slot [I].
- **Copy:** take both entries' bytes as they are. Copy the 0x1F0-byte record, which brings the flag along, then re-encrypt the menu block as in DS1R.

### Lies of P [V, partly]

- **Files:**
  - `Account_N.sav` (N is 1 or 2)
  - `OptionSlot.sav`
  - `SaveData-N_Character_M.sav`

  All are plain UE GVAS, unencrypted. What N means wasn't checked.
- **Character file:**
  - Holds `CharacterSaveData`: name, play time, level and items.
  - Has no account ID.
- **Account file:**
  - `CharacterStorageList` lists each character's name, level, last location, play time and NG+ count.
  - Also holds `LastPlayCharacterName`.
  - Records the account ID as text.
- **Copy:** copy the character file, then add or replace its entry in `CharacterStorageList`. That means rewriting a property tree of variable-length records with size fields, so it needs a GVAS reader and writer. This is a separate design, not a layout table.

### Nightreign and AC6 [I]

Neither game has slots to move a character between:
- **Nightreign:** progress is one save per account, shared by the nightfarers.
- **AC6:** one game per account.

Moving a whole save to another account is a restore, not a character move. Neither was checked on bytes.

## What it would take

1. **One copy routine, driven by a layout table.** Each game's entry gives:
   - its slot entries (one or two per slot)
   - its key, if any
   - its menu entry
   - where the in-use flag is: a byte array, or at the start of each record
   - its first record and record length
   - its name and level offsets
   - whether slot data holds the SteamID64, and where the menu block keeps it
   - its main files

   `summary::Layout` already holds part of this. `characters::copy` checks slot numbers against `elden_ring::SLOT_COUNT`; every game here has 10 slots, but the count should come from the layout.
2. **Encryption in `sl2`:** a `seal(entry, key, data)` that encrypts with the entry's own IV and recomputes the MD5. It's the inverse of `decrypt`, with the same `cbc` crate. Writing the data back the same length keeps the padding as it was.
3. **Account rewrite:** Elden Ring's search-and-replace, shared. Sekiro and DS3 use it. DS1R and DS2 have no ID in slot data, so they skip it and report nothing changed.
4. **Listing:**
   - **DS1R, DS2 and DS3:** names and levels.
   - **Sekiro:** play time and place instead of a name, so the UI and CLI need a fallback label.
5. **Manifest, docs and UI:** a `"characters"` value for each game.
   - `character_files` gives each game's main files: DS3 `.sl2` and `.co2`, the others their one file.
   - The user guide's "Moving characters (Elden Ring)" section covers every supported game.

Suggested order:
1. **Sekiro:** no encryption and Elden Ring's shape, so it proves the layout table with the fewest new parts.
2. **DS1R:** adds re-encryption but no ID rewrite. The owner's save has 6 characters to test with.
3. **DS3:** adds the ID rewrite inside encrypted data.
4. **DS2 and SotFS:** two entries per slot, and the flag inside the record.
5. **Lies of P:** its own design.

Before each game ships, the owner should copy a character into an empty slot of their own save, load it, and play a little. Bonfire takes a safety snapshot first. For Sekiro and DS3, a copy from another account's save would also check the ID rewrite.

## Still open

- **Loading a copied character in each game.** The files can't show whether the game accepts it.
  - **DS1R and DS2:** with no ID in the slot data, whether the game ties a character to its account some other way.
  - **All games:** whether a slot's data records its own slot number. Elden Ring's copy doesn't need to change one; for the others, only a copy into a different slot that then loads can show it.
- **DS3:** a second character, to confirm the 0x22A summary step (#101).
- **DS2:** whether record +0x4E is the level, checked against the level the game shows.
- **The 0/1 fields** (DS1R +0x1068, DS3 +0x264A, Sekiro +0xB0): what they are. Each is a single byte that flips from save to save, not one per slot, so a copy can leave them alone [I].
- **Lies of P:** what N means in its file names, and the design of a GVAS writer.
