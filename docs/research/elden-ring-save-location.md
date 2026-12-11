# Can Bonfire derive an in-game location for a snapshot? (Elden Ring first)

Researched 2026-12-11. Read-only; nothing in the repo was changed.
Tags: **[V]** = verified in source code I read (file cited). **[I]** = my inference, not checked against a real save.
I found no real `.sl2` on this machine, so **no offset here has been tested against real bytes.**

## Sources (cloned and read)

| Source | What it is | License | Last commit |
|---|---|---|---|
| ClayAmore/ER-Save-Editor `src/save/common/save_slot.rs`, `user_data_10.rs`, `src/db/graces.rs` | Rust editor | Apache-2.0 | 2024-06-21 (pre-DLC) |
| ClayAmore/ER-Save-Lib `src/save/user_data_x.rs`, `user_data_10.rs`, `src/regulation/`, `src/api/text/place_name*.rs` | Rust library (deku), the newer rewrite of the above | **none stated** (GitHub reports no license) | 2026-05-15 |
| oisis/EldenRing-SaveForge `backend/core/section_eventflags.go`, `structures.go` | Go editor | GPL-3.0 | 2026-11-19 |
| Hapfel1/er-save-manager `parser/user_data_x.py`, `user_data_10.py`, `data/grace_data.py`, `data/grace_entities.json`, `games/DS3/*`, `games/Sekiro/*` | Python manager for ER, DS3, Sekiro and others | **source-available, no redistribution** since 2026-07-22 (MIT before that) | 2026-12-11 |
| soulsmods/Paramdex `ER/Names/BonfireWarpParam.txt` | Community param row names | none stated | 2026-03-06 |
| tremwil/DS3SaveUnpacker (cited by er-save-manager for the DS3 key) | DS3 decryptor | MIT | 2021 |

SaveForge's comments cite er-save-manager's `user_data_x.py` line numbers, so these sources are not fully independent.

---

## 1. Which fields hold the location, and where they are

### 1a. Map ID in the profile summary: fixed offset, and Bonfire already reads this block **[V]**
ER-Save-Lib `user_data_10.rs` `Profile` and er-save-manager `user_data_10.py:182-206` lay out each 0x24C profile summary (the block Bonfire reads at `PROFILES_OFFSET`) like this:

| Offset | Field |
|---|---|
| +0x00 | name, 16 UTF-16 units + u16 terminator |
| +0x22 | level u32 (matches Bonfire's `LEVEL_OFFSET`) |
| +0x26 | `seconds_played` u32 |
| +0x2A | `runes_memory` u32 |
| +0x2E | **`map_id` [u8; 4]** |
| +0x32 | unknown u32 (`unk0x34` in ER-Save-Lib) |

ER-Save-Editor's older struct reads the same 4-byte fields after the level but leaves them unnamed.

- **Format [V]:** er-save-manager `world_state_tab.py:576` formats the bytes as `m{d[3]:02}_{d[2]:02}_{d[1]:02}_{d[0]:02}`. The bytes are little-endian: `[00, 36, 42, 60]` → `m60_42_36_00`.
- The slot data has a second copy at slot-data `+0x4`, after the u32 version (all three parsers). It is also fixed.
- **[I]** In DS3, the matching load-screen field right after the map key (+0x32) is a **PlaceName FMG id** (er-save-manager `games/DS3/character_ops.py:42-43`). ER's +0x32 has the same position and size, so it *may* also be a place-name id. That would give a name with no table at all beyond PlaceName. This is unconfirmed. Dump the field from a real save first; it's a 5-minute check.

**What a map ID is good for:** legacy dungeons and caves have their own area numbers (`m10` Stormveil, `m11` Leyndell, `m12` underground, `m13` Farum Azula, `m14` Raya Lucaria, `m15` Haligtree, `m16` Volcano Manor, `m30/m31/m32…` catacombs, caves and tunnels, `m20-m28` DLC dungeons). For these, a small area→name table (~30-60 rows) is enough. The open world, though, is split into `m60_XX_YY` tiles (base game) and `m61_XX_YY` tiles (DLC). Turning a tile into a region ("Altus Plateau") needs a tile→region table. er-save-manager's `locations.json` (101 KB) is one, but we can't reuse it because of its license.

### 1b. Last rested Site of Grace: needs a walk of the slot data **[V]**
Three parsers agree that the slot data holds a u32 `last_rested_grace` = **BonfireWarpParam `bonfireEntityId` + 1000**:
- ER-Save-Lib `user_data_x.rs:120`
- SaveForge `section_eventflags.go`
- er-save-manager `grace_data.py:64` and `user_data_x.py:332`

It sits in a 29-byte (0x1D) block of scalars just before the event-flag bitfield. The bitfield is 0x1BF99F bytes followed by a 0 terminator.

```
u8 x3 | u32 deaths | i32 char_type | u8 online | u32 char_type_online | u32 last_rested_grace | u8 not_alone | u32 timer | u32 unk
                                                                         ^ +0x10 into the block = event_flags_start − 13
```
ER-Save-Editor's older parser skips exactly `0x1d` bytes at the same point, which is consistent with this.

**It's not at a fixed offset.** To reach it, you walk everything before it (ER-Save-Lib `UserDataX`). These parts vary in length:
- The **gaitem map**: 0x1400 entries, or 0x13FE when slot `version <= 81`. Each entry is 8 bytes, plus 8 for armor handles (`0x9…`), or plus 13 for weapon handles (`0x8…`).
- `AcquiredProjectiles` (count × 8)
- `Regions` (count × 4)
- `MenuSaveLoad` (size field)
- `TutorialData` (size field)
- Two slot-`version` gates (≥65, ≥66), which fall *after* this field, so they don't affect it.

Everything else in between has a fixed size. SaveForge does the same walk (`structures.go:355-437`) and has a `FindPattern` fallback for one anchor. Doing it right means porting about 15 struct sizes from ER-Save-Lib or SaveForge.

**[I]** The entity id also encodes the map: `1042361950` is in `m60_42_36`, and `10001950` is in `m10_00`. So once found, the grace value gives a map ID too.

### Stability across patches and DLC
- **[V]** The layout carries a slot `version` field, and parsers branch on it (≤81, <65, <66). The gaitem count changed once, so patches do change this layout.
- **[V]** The profile-summary offsets have held from ER-Save-Editor (2024) through er-save-manager (Dec 2026), DLC included.
- **[I]** The profile-summary map ID is the low-risk read. The `last_rested_grace` walk is the fragile one: if a future patch inserts a field before the event flags, it breaks silently. Mitigation: sanity-check the walk by requiring the 0 terminator after 0x1BF99F flag bytes and `character_type_online ∈ {0, 8}`; both are asserted in ER-Save-Lib. If a check fails, show no location.

## 2. Where names come from
- **Grace names [V]:** Paramdex `ER/Names/BonfireWarpParam.txt` has **419 lines**, keyed by *param row id*, with DLC included, e.g. `100000 [Stormveil Castle] Godrick the Grafted`. The `[Region]` prefix gives the region for free. But the save stores `bonfireEntityId`, not the row id. Joining the two needs the BonfireWarpParam table (row id → `bonfireEntityId`, `textId1` → PlaceName FMG).
  - That table is in **the game's regulation, which is also stored inside the save** (Bonfire's doc comment: "more entries after that (the game's regulation)"). ER-Save-Lib's `regulation.rs` decrypts it (AES-256-CBC with a fixed key, then DCX/zstd, then BND4 of params).
  - Parsing it at runtime is possible but heavy: aes + cbc + zstd crates, plus a param reader.
- **Simpler [V]:** a static `entityId → name` table. er-save-manager ships exactly this (`grace_entities.json`, 16 KB, 419 vanilla and 478 Convergence-mod rows, DLC included), but **its license forbids redistribution, so don't copy it.** Generate our own once: dump BonfireWarpParam from a regulation with ER-Save-Lib or Smithbox and join it to Paramdex names. ~420 rows is ~15-20 KB as a Rust `match` or `phf` map.
- **Area/region names [V]:** ER-Save-Lib `api/text/place_name.rs`, plus `_dlc01` and `_dlc02` files, is the PlaceName FMG as a 1054-line Rust map (e.g. `11000 → "Leyndell, Royal Capital"`). ER-Save-Editor (Apache-2.0) has hand-made `graces.rs` and `map_name.rs` tables, but they're keyed by the grace **event flag** (e.g. 71190, 76101), not the entity id, and they predate the DLC.
- **License [I]:** the names themselves are FromSoftware game text. Every community tool ships them, and a factual list of place names is low risk, but it isn't licensed. ER-Save-Lib and Paramdex state no license, so treat them as references and regenerate the table ourselves. Don't vendor their files.
- **Mods [V]:** er-save-manager keeps a separate Convergence table because overhaul mods move graces. On modded saves, unknown ids must fall back to nothing, or to the raw map ID.

## 3. Which slot is "the" relevant one
- **[V]** No parser I read documents a "last played slot" field. USER_DATA_10 has the 10 in-use bytes and the summaries. Its `CSMenuSystemSaveLoad` block (0x1808 bytes) is parsed only for appearance presets. ER-Save-Editor and er-save-manager both work on a slot the user picks.
- **[I] Recommended heuristic, which fits Bonfire well:** Bonfire already MD5s every slot (`Slot::checksum_ok`) and keeps a history of snapshots. Compare each snapshot with the one before it: **the slot whose data changed is the one being played**, and its summary's `seconds_played` (+0x26) went up. With no previous snapshot, use the in-use slot with the highest `seconds_played`, or show the location per character.

## 4. Dark Souls III and Sekiro
- **DS3 [V]:** Per-entry AES-128-CBC with a public fixed key `FD464D695E69A39A10E319A7ACE8B7FA` (tremwil/DS3SaveUnpacker, MIT; er-save-manager `games/DS3/parser.py`). Each entry is MD5, then IV, then PKCS7 ciphertext; the global entry is entry 10.
  - The decrypted global entry has a load-screen directory (base 4258, stride 554). Each entry holds **map key at +0x2E and a PlaceName FMG id at +0x32**, which is what the DS3 load screen shows (`character_ops.py:28-60`).
  - So DS3 location = decrypt entry 10, then read a u32 at a fixed offset, then look it up in a small PlaceName table. Moderate effort: AES only, no walk. It needs the `aes` and `cbc` crates. The slot also holds a "last point" (bonfire entity), but reading it needs a directory walk.
- **Sekiro [V]:** **not encrypted**, despite what the brief assumed (er-save-manager `games/Sekiro/parser.py`: "Entries are not encrypted"; it's just MD5 + data). The global entry 10 load-screen record has **map id at +0x10**, and slot section 1001 has a copy at +0x130 (`Sekiro/slot.py:18,60`). I found no idol or place-name field documented, so a name would need a map-id → area table.

## 5. Recommendation

**Ship in steps, Elden Ring only, read-only, with no location on any doubt.**

1. **Step 1 (S, low risk):** read `map_id` (+0x2E) and `seconds_played` (+0x26) from the profile summary Bonfire already parses. In the same pass, dump +0x32 from a real save to test the place-name hypothesis.
   - Show "Stormveil Castle" for legacy dungeons via a small area table. Show the coarse open-world name for `m60`/`m61`, or leave it out.
   - If +0x32 turns out to be a PlaceName id, this step alone gives a good location: only a ~300-row PlaceName table is needed and no walk.
   - Also add the changed-slot heuristic for picking the character.
2. **Step 2 (M, medium risk):** last rested grace name.
   - Port the slot walk up to the pre-event-flags block (~15 fixed sizes plus the variable gaitem, projectile, region, menu and tutorial parts) and validate it with the terminator and `character_type_online` checks.
   - Ship a self-generated ~420-row `entityId → "Region — Grace"` table.
   - Test with real saves from base game, DLC and Seamless Co-op `.co2`.
3. **DS3 (M):** AES decryption plus a fixed-offset PlaceName id; cheap after that. **Sekiro (S-M):** map id only.

**Overall:** feasible. **S** for the summary map ID, **M** for the grace name. The main risks are silent breakage after a game patch (handled by the validation checks), mod saves (fall back to nothing), and the unlicensed origin of the name tables (regenerate them ourselves, never copy er-save-manager data).

---

### Summary
1. ER's profile summary, which Bonfire already reads, has `map_id` at a fixed **+0x2E** (and `seconds_played` at +0x26), formatted `mAA_BB_CC_DD`. That's an easy, low-risk coarse location.
2. The last rested grace (`bonfireEntityId + 1000`) is in the slot data, 13 bytes before the event flags. Reaching it means walking variable-length structures (gaitem map and others), so it breaks more easily when a patch changes the layout.
3. Names: ~420 graces (DLC included). Build our own `entityId → name` table from BonfireWarpParam + Paramdex names. Don't copy er-save-manager's table: its license forbids redistribution.
4. No save field tells which slot was played last. Use the slot whose MD5 or `seconds_played` changed since the previous snapshot. DS3 is AES with a public key and stores a PlaceName id at a fixed offset. Sekiro is *not* encrypted and stores a map id.
5. Recommendation: ER only. Step 1 (S) reads the summary map ID and checks whether summary +0x32 is a PlaceName id. Step 2 (M) adds the grace name with a validated walk. Show nothing when unsure.
