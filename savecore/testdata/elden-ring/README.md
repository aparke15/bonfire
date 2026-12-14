# Elden Ring save fixtures

These are real `ER0000.sl2` saves from the owner's own play, trimmed for tests. Each `.zip` holds one `ER0000.sl2`. Findings: issue #56 and [`docs/research/elden-ring-save-location.md`](../../../docs/research/elden-ring-save-location.md).

How they were made:

- The owner's SteamID64 is replaced everywhere it appears (the general data and inside each slot) by `76561197960265729`.
- The game's regulation after the general data is dropped. The file ends at `MIN_LEN`.
- In each slot, everything after the event flags (after their terminator byte) is zeroed. That part holds online data, including other players' character names.
- The general data is zeroed except the SteamID, the active flags and the profile summaries.
- Character names are placeholders (`Char A` to `Char K`), in the profile summaries and in the slot data.
- Every slot MD5 and the general data MD5 are recomputed, so checksums pass.

## `locations.sl2`

Slots from three snapshots, chosen to cover different kinds of place. The values come from the profile summary (`map_id` at +0x2E, place ID at +0x32) and from the last rested grace in the slot data (entity ID + 1000, stored 13 bytes before the event flags).

| Slot | Name | Level | Map ID | Place ID | Last grace entity | Where the character was (owner) |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | Char A | 1 | `m11_10_00_00` | 11100 | 11101950 | Roundtable Hold |
| 1 | Char B | 94 | `m21_01_00_00` | 21010 | 21011954 | Shadow Keep, Specimen Storehouse: Dark Chamber Entrance |
| 2 | Char C | 1 | `m60_43_53_00` | 63002 | 1043531951 | Capital Outskirts: Outer Wall Battleground |
| 3 | Char D | 1 | `m13_00_00_00` | 13000 | 13001956 | Crumbling Farum Azula |
| 4 | Char E | 36 | `m10_00_00_00` | 10000 | 10001957 | Stormveil Castle |
| 5 | Char F | 1 | `m60_52_53_00` | 65001 | 1052531950 | Mountaintops of the Giants, Flame Peak: Foot of the Forge |
| 6 | Char G | 9 | `m60_43_37_00` | 61000 | 1043371950 | Limgrave, east of the bridge below Agheel Lake North (respawned at Agheel Lake North) |
| 7 | Char G | 9 | `m60_42_36_00` | 61000 | 1042361951 | Limgrave (a later save of slot 6) |
| 8, 9 | — | | | | | empty |

Slots 0, 1, 3–6 are from the 2026-12-10 20:28 quicksave, slot 2 from the 2026-11-30 17:59 quicksave, and slot 7 from the 2026-12-10 21:49 safety snapshot.

In every slot, scanning the slot data for a value that meets all three of these conditions finds exactly one hit, the grace above:

- (value − 1000) is shaped like a grace entity ID: last four digits 1950–1999
- the byte `0x1BF99F` after the event flags start (value offset + 13) is 0
- the u32 just before the value (`character_type_online`) is 8

## `played-before.sl2` and `played-after.sl2`

These are two consecutive snapshots (the 2026-12-10 20:28 quicksave and the 20:30 safety snapshot). Slot data and everything in the general data except the SteamID, active flags and profile summaries are zeroed, because they are only for working out which character was played. Between them, only slot 6 (Char G) changed its `seconds_played` (+0x26): 8m16s → 9m29s.

Slots 0, 1 and 3–6 of `locations.sl2` come from the same 20:28 quicksave as `played-before.sl2`, with the same summaries. Tests that need graces on the played pair copy that slot data in (`fake::played_with_graces`).
