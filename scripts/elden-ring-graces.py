#!/usr/bin/env python3
"""Regenerates Bonfire's Elden Ring name tables from the game's own data:

- savecore/src/characters/elden_ring/grace/names.rs: Site of Grace names by
  entity ID.
- savecore/src/characters/elden_ring/places.rs: place names by the place ID
  a save's profile summary records, with the maps each one is read in.

    python scripts/elden-ring-graces.py --game "<Steam>/steamapps/common/ELDEN RING/Game" \
        --smithbox <a Smithbox checkout>

What it reads, all from the installed game:

- eldenring.exe: its file version, noted in places.rs.
- regulation.bin: the BonfireWarpParam rows. Each row is one grace, with its
  `bonfireEntityId` (what the save stores, + 1000), `bonfireSubCategoryId`
  (the group the map menu lists it under) and `textId1`, the ID of its name
  in the PlaceName text. Also the BonfireWarpSubCategoryParam rows: each
  group's `textId`, its name in the menu text.
- msg/engus/item_dlc02.msgbnd.dcx, inside Data0.bdt: the English PlaceName
  text (PlaceName.fmg, PlaceName_dlc01.fmg and PlaceName_dlc02.fmg).
- msg/engus/menu_dlc02.msgbnd.dcx, inside Data0.bdt: the English menu text
  (GR_MenuText.fmg and its _dlc01 and _dlc02), which names the groups.

Grace rows whose text ID has no English name (unused rows) are left out.
places.rs's module docs say how places and their maps are worked out.

The regulation and the archives are encrypted with keys the modding tools
publish. This script doesn't carry them: it reads them from a checkout of
Smithbox (https://github.com/vawser/Smithbox, GPL-3.0), from `Keys.cs`
(ER_REGULATION_KEY) and `ArchiveKeys.cs` (EldenRingKeys). Files in the
archives are compressed with Oodle, so this runs on Windows only, using the
game's own oo2core_6_win64.dll.

Needs Python 3.10+ with `cryptography` and `zstandard`.
"""

import argparse
import collections
import ctypes
import pathlib
import re
import string
import struct
import sys
import zlib

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.serialization import load_pem_public_key
import zstandard

PLACE_NAME_FMGS = ("PlaceName.fmg", "PlaceName_dlc01.fmg", "PlaceName_dlc02.fmg")
MENU_TEXT_FMGS = ("GR_MenuText.fmg", "GR_MenuText_dlc01.fmg", "GR_MenuText_dlc02.fmg")
MSGBND = "/msg/engus/item_dlc02.msgbnd.dcx"
MENU_MSGBND = "/msg/engus/menu_dlc02.msgbnd.dcx"
ELDEN_RING = pathlib.Path(__file__).resolve().parent.parent / "savecore/src/characters/elden_ring"
OUT = ELDEN_RING / "grace/names.rs"
PLACES_OUT = ELDEN_RING / "places.rs"

# One BonfireWarpParam row.
Grace = collections.namedtuple("Grace", "row_id entity_id sub_category text_id")


def search(root, name, pattern):
    """The first match of `pattern` in a file called `name` under `root`."""
    for path in sorted(pathlib.Path(root).rglob(name)):
        match = re.search(pattern, path.read_text(encoding="utf-8-sig"), re.S)
        if match:
            return match
    sys.exit(f"no {name} under {root} matches {pattern}")


def regulation_key(smithbox):
    match = search(smithbox, "Keys.cs", r'ER_REGULATION_KEY\s*=\s*ParseHexString\("([0-9A-Fa-f ]+)"\)')
    return bytes.fromhex(match.group(1).replace(" ", ""))


def archive_key(smithbox, archive):
    pem = r"(-----BEGIN RSA PUBLIC KEY-----.*?-----END RSA PUBLIC KEY-----)"
    match = search(smithbox, "ArchiveKeys.cs", rf'EldenRingKeys = new.*?\["{archive}"\]\s*=\s*@"{pem}"')
    return load_pem_public_key(match.group(1).encode()).public_numbers()


def file_version(path):
    """A Windows executable's file version, such as 2.7.2.0."""
    version = ctypes.WinDLL("version")
    version.GetFileVersionInfoSizeW.restype = ctypes.c_uint32
    version.GetFileVersionInfoSizeW.argtypes = [ctypes.c_wchar_p, ctypes.c_void_p]
    version.GetFileVersionInfoW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
    version.VerQueryValueW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_void_p, ctypes.c_void_p]
    size = version.GetFileVersionInfoSizeW(str(path), None)
    info = ctypes.create_string_buffer(size)
    fixed, length = ctypes.c_void_p(), ctypes.c_uint32()
    if not (
        size
        and version.GetFileVersionInfoW(str(path), 0, size, info)
        and version.VerQueryValueW(info, "\\", ctypes.byref(fixed), ctypes.byref(length))
    ):
        sys.exit(f"{path} has no version")
    # VS_FIXEDFILEINFO: dwFileVersionMS and dwFileVersionLS at +0x08.
    high, low = struct.unpack_from("<II", ctypes.string_at(fixed.value, length.value), 0x08)
    return f"{high >> 16}.{high & 0xFFFF}.{low >> 16}.{low & 0xFFFF}"


def dcx(data, oodle_dll):
    """Decompresses a DCX container (zstd, deflate or Oodle Kraken)."""
    assert data[:4] == b"DCX\0", data[:16]
    kind = data[0x28:0x2C]
    size, packed_size = struct.unpack_from(">II", data, 0x1C)
    packed = data[0x4C:0x4C + packed_size]
    if kind == b"ZSTD":
        return zstandard.ZstdDecompressor().decompress(packed, max_output_size=size)
    if kind == b"DFLT":
        return zlib.decompress(packed)
    if kind == b"KRAK":
        oodle = ctypes.WinDLL(str(oodle_dll))
        decompress = oodle.OodleLZ_Decompress
        decompress.restype = ctypes.c_int64
        decompress.argtypes = [ctypes.c_char_p, ctypes.c_int64, ctypes.c_void_p, ctypes.c_int64]
        decompress.argtypes += [ctypes.c_int] * 3 + [ctypes.c_void_p, ctypes.c_int64]
        decompress.argtypes += [ctypes.c_void_p] * 3 + [ctypes.c_int64, ctypes.c_int]
        # The same call now and then returns 0 for input it decompresses on
        # the next try (about one call in five here), so try a few times.
        for _ in range(10):
            out = ctypes.create_string_buffer(size)
            got = decompress(packed, len(packed), out, size, 1, 0, 0, None, 0, None, None, None, 0, 3)
            if got == size:
                return out.raw
        sys.exit(f"Oodle couldn't decompress {size} bytes")
    sys.exit(f"unknown DCX compression {kind}")


def utf16z(data, at):
    end = at
    while data[end:end + 2] != b"\0\0":
        end += 2
    return data[at:end].decode("utf-16-le")


def bnd4(data):
    """{name: data} for the files in a BND4 binder."""
    assert data[:4] == b"BND4", data[:16]
    count = struct.unpack_from("<i", data, 0x0C)[0]
    header_size = struct.unpack_from("<q", data, 0x20)[0]
    assert data[0x30] == 1 and header_size == 0x24, "expected UTF-16 names and 0x24-byte file headers"
    files = {}
    for i in range(count):
        header = 0x40 + i * header_size
        size = struct.unpack_from("<q", data, header + 0x08)[0]
        offset, _, name_at = struct.unpack_from("<Iii", data, header + 0x18)
        files[utf16z(data, name_at).rsplit("\\", 1)[-1]] = data[offset:offset + size]
    return files


def regulation_binder(regulation, key):
    """The params binder inside regulation.bin."""
    iv, body = regulation[:16], regulation[16:]
    decryptor = Cipher(algorithms.AES(key), modes.CBC(iv)).decryptor()
    return dcx(decryptor.update(body) + decryptor.finalize(), None)


def param_rows(param):
    """(row ID, offset of the row's data) for every row of a PARAM file."""
    for i in range(struct.unpack_from("<H", param, 0x0A)[0]):
        row_id, _, at, _ = struct.unpack_from("<iiqq", param, 0x40 + i * 0x18)
        yield row_id, at


def bonfire_warp_rows(params):
    """A Grace for every BonfireWarpParam row."""
    param = params["BonfireWarpParam.param"]
    rows = []
    for row_id, at in param_rows(param):
        # BONFIRE_WARP_PARAM_ST: bonfireEntityId at +0x08, bonfireSubCategoryId
        # at +0x14, textId1 at +0x30.
        entity_id = struct.unpack_from("<I", param, at + 0x08)[0]
        sub_category = struct.unpack_from("<i", param, at + 0x14)[0]
        text_id = struct.unpack_from("<i", param, at + 0x30)[0]
        rows.append(Grace(row_id, entity_id, sub_category, text_id))
    return rows


def sub_category_rows(params):
    """{row ID: textId} for every BonfireWarpSubCategoryParam row, the groups
    the map menu lists graces in."""
    param = params["BonfireWarpSubCategoryParam.param"]
    # BONFIRE_WARP_SUB_CATEGORY_PARAM_ST: textId at +0x04, in the menu text.
    return {row_id: struct.unpack_from("<i", param, at + 0x04)[0] for row_id, at in param_rows(param)}


def rsa_public_decrypt(data, key):
    size = (key.n.bit_length() + 7) // 8
    out = bytearray()
    for i in range(0, len(data), size):
        block = pow(int.from_bytes(data[i:i + size], "big"), key.e, key.n)
        out += block.to_bytes(size - 1, "big")
    return bytes(out)


def path_hash(path):
    value = 0
    for char in path.lower():
        value = (value * 0x85 + ord(char)) & 0xFFFF_FFFF_FFFF_FFFF
    return value


def archive_file(game, archive, key, path):
    """One file from Data<n>.bdt, decrypted and decompressed."""
    bhd = rsa_public_decrypt((game / f"{archive}.bhd").read_bytes(), key)
    assert bhd[:4] == b"BHD5", bhd[:16]
    wanted = path_hash(path)
    bucket_count, buckets = struct.unpack_from("<ii", bhd, 0x10)
    for bucket in range(bucket_count):
        count, at = struct.unpack_from("<ii", bhd, buckets + bucket * 8)
        for i in range(count):
            name_hash, padded, size, offset, _, aes = struct.unpack_from("<QiiqqQ", bhd, at + i * 40)
            if name_hash != wanted:
                continue
            with open(game / f"{archive}.bdt", "rb") as bdt:
                bdt.seek(offset)
                data = bytearray(bdt.read(padded))
            if aes:
                aes_key = bhd[aes:aes + 16]
                for r in range(struct.unpack_from("<i", bhd, aes + 16)[0]):
                    start, end = struct.unpack_from("<qq", bhd, aes + 20 + r * 16)
                    if start != -1 and end > start:
                        decryptor = Cipher(algorithms.AES(aes_key), modes.ECB()).decryptor()
                        data[start:end] = decryptor.update(bytes(data[start:end])) + decryptor.finalize()
            # The unpadded size is 0 when the file needs no padding.
            return dcx(bytes(data[:size] if size else data), game / "oo2core_6_win64.dll")
    sys.exit(f"{path} isn't in {archive}")


def fmg(data):
    """{text ID: text} of an FMG (version 2, as in Elden Ring)."""
    assert data[2] == 2, data[:4]
    group_count = struct.unpack_from("<i", data, 0x0C)[0]
    offsets = struct.unpack_from("<q", data, 0x18)[0]
    texts = {}
    for group in range(group_count):
        index, first, last, _ = struct.unpack_from("<iiii", data, 0x28 + group * 16)
        for k, text_id in enumerate(range(first, last + 1)):
            at = struct.unpack_from("<q", data, offsets + (index + k) * 8)[0]
            if at > 0:
                texts[text_id] = utf16z(data, at)
    return texts


def texts(game, key, msgbnd, fmgs):
    """{text ID: text} from the FMGs `fmgs` of the binder `msgbnd`, later
    FMGs (the DLC's) overriding earlier ones."""
    files = bnd4(archive_file(game, "Data0", key, msgbnd))
    out = {}
    for name in fmgs:
        out.update(fmg(files[name]))
    return out


def rust_string(text):
    assert text.isprintable(), repr(text)
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def write_graces(rows, names, version):
    graces = {}
    for row in rows:
        name = names.get(row.text_id, "").strip()
        if not name:
            print(f"skipped row {row.row_id} (entity {row.entity_id}): no name for text {row.text_id}", file=sys.stderr)
            continue
        assert row.entity_id not in graces, row.entity_id
        graces[row.entity_id] = name

    lines = [
        "//! Elden Ring Site of Grace names by entity ID, from the game's own data.",
        "//! Generated by `scripts/elden-ring-graces.py`; rerun it rather than editing.",
        "//!",
        "//! Each row is a BonfireWarpParam row's `bonfireEntityId`, named by its",
        "//! `textId1` in the English PlaceName text. Rows with no name are left out.",
        f"//! Source: regulation.bin version {version},"
        f" {len(rows)} rows, {len(graces)} named.",
        "",
        "/// (entity ID, grace name), sorted by entity ID.",
        "pub(super) const GRACES: &[(u32, &str)] = &[",
    ]
    lines += [f"    ({entity_id}, {rust_string(name)})," for entity_id, name in sorted(graces.items())]
    lines.append("];")
    OUT.write_bytes(("\n".join(lines) + "\n").encode("utf-8"))
    print(f"wrote {len(graces)} graces from {len(rows)} rows to {OUT}", file=sys.stderr)


# Maps, as they sort in places.rs: (OPEN_WORLD, area) or (BLOCK, area, block).
OPEN_WORLD, BLOCK = 0, 1


def grace_map(grace):
    """The map a grace is in, from its entity ID: `AABB19xx` is in the
    numbered map `mAA_BB`, `10XXZZ19xx` in a tile of the open world `m60` and
    `20XXZZ19xx` in one of the DLC's, `m61`."""
    entity_id = grace.entity_id
    if 1_000_000_000 <= entity_id < 1_100_000_000:
        return (OPEN_WORLD, 60)
    if 2_000_000_000 <= entity_id < 2_100_000_000:
        return (OPEN_WORLD, 61)
    if 10_000_000 <= entity_id < 100_000_000:
        return (BLOCK, entity_id // 1_000_000, entity_id // 10_000 % 100)
    sys.exit(f"can't tell the map of grace {entity_id} (row {grace.row_id})")


def places(graces, groups, place_names, menu_text):
    """{place ID: (name, {map})}: every area name in the PlaceName text, with
    the maps it's read in (see the places.rs docs)."""
    areas = {}
    for place_id, name in place_names.items():
        if 10_000 <= place_id < 100_000 and name.strip():
            areas[place_id] = name.strip()
    by_name = {}
    for place_id, name in areas.items():
        assert name not in by_name, f"two areas are called {name}"
        by_name[name] = place_id

    # A map-menu group is named after an area. Most groups have the area's
    # ID, but the DLC's open-world groups are shorter (6800 is "Gravesite
    # Plain", area 68000), so match them by name.
    group_area = {}
    for group, text_id in groups.items():
        name = menu_text.get(text_id, "").strip()
        if name in by_name:
            group_area[group] = by_name[name]
        else:
            print(f"skipped map-menu group {group}: {name!r} isn't an area", file=sys.stderr)

    maps = {place_id: set() for place_id in areas}
    for grace in graces:
        if grace.sub_category in group_area:
            maps[group_area[grace.sub_category]].add(grace_map(grace))
        elif grace.sub_category > 0:
            print(f"skipped grace {grace.entity_id}: group {grace.sub_category} has no area", file=sys.stderr)

    for place_id, found in maps.items():
        if place_id < 60_000:
            # A place in a numbered map: `AABBc` is in `mAA_BB`. The graces
            # bear this out: each such place with graces has one there.
            own = (BLOCK, place_id // 1000, place_id // 10 % 100)
            assert not found or own in found, (place_id, sorted(found))
            found.add(own)
    out = {}
    for place_id, name in sorted(areas.items()):
        if maps[place_id]:
            out[place_id] = (name, maps[place_id])
        else:
            print(f"skipped place {place_id} ({name}): no map", file=sys.stderr)
    return out


def rust_map(map_):
    return f"OpenWorld({map_[1]})" if map_[0] == OPEN_WORLD else f"Block({map_[1]}, {map_[2]})"


def rust_row(place_id, map_, name):
    """One row of PLACES, laid out as rustfmt does: on one line unless its
    items take more than 60 columns."""
    items = [str(place_id), rust_map(map_), rust_string(name)]
    if len(", ".join(items)) <= 60:
        return [f"    ({', '.join(items)}),"]
    return ["    ("] + [f"        {item}," for item in items] + ["    ),"]


def write_places(table, game_version, regulation_version):
    rows = []
    for place_id, (name, maps) in table.items():
        for map_ in sorted(maps):
            rows += rust_row(place_id, map_, name)
    row_count = sum(len(maps) for _, maps in table.values())
    text = string.Template(PLACES_TEMPLATE).substitute(
        game_version=game_version,
        regulation_version=regulation_version,
        place_count=len(table),
        row_count=row_count,
        rows="\n".join(rows),
    )
    PLACES_OUT.write_bytes(text.encode("utf-8"))
    print(f"wrote {len(table)} places in {row_count} rows to {PLACES_OUT}", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--game", required=True, type=pathlib.Path, help="the game's Game folder")
    parser.add_argument("--smithbox", required=True, type=pathlib.Path, help="a Smithbox checkout, for the keys")
    args = parser.parse_args()

    game_version = file_version(args.game / "eldenring.exe")
    binder = regulation_binder((args.game / "regulation.bin").read_bytes(), regulation_key(args.smithbox))
    # The binder's version string, such as 11730034.
    version = binder[0x18:0x20].decode("ascii")
    params = bnd4(binder)
    rows = bonfire_warp_rows(params)
    key = archive_key(args.smithbox, "Data0")
    names = texts(args.game, key, MSGBND, PLACE_NAME_FMGS)
    menu_text = texts(args.game, key, MENU_MSGBND, MENU_TEXT_FMGS)

    write_graces(rows, names, version)
    write_places(places(rows, sub_category_rows(params), names, menu_text), game_version, version)


PLACES_TEMPLATE = """\
//! Elden Ring place names by place ID (the u32 at `+0x32` of a profile
//! summary), from the game's own data. Generated by
//! `scripts/elden-ring-graces.py`; rerun it rather than editing.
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
//!
//! Source: eldenring.exe $game_version, regulation.bin version $regulation_version,
//! $place_count places in $row_count rows.

use super::MapId;
use Map::{Block, OpenWorld};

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

/// `(place ID, map, name)`, sorted by place ID: a row for each map a place
/// is read in.
const PLACES: &[(u32, Map, &str)] = &[
$rows
];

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

    #[test]
    fn a_place_has_one_name_and_each_map_once() {
        for (index, (id, map, name)) in PLACES.iter().enumerate() {
            assert!((10_000..100_000).contains(id), "{id} isn't an area name");
            for (other, other_map, other_name) in &PLACES[index + 1..] {
                assert!(other >= id, "{other} is listed after {id}");
                if other == id {
                    assert_ne!(other_map, map, "{id} lists {map:?} twice");
                    assert_eq!(other_name, name, "{id} has two names");
                }
            }
        }
    }

    #[test]
    fn a_place_in_a_numbered_map_is_read_there() {
        // `AABBc` is in `mAA_BB`: 30020 in m30_02.
        for (id, ..) in PLACES.iter().filter(|(id, ..)| *id < 60_000) {
            let own = map((id / 1000) as u8, (id / 10 % 100) as u8, 0, 0);
            assert!(name(*id, own).is_some(), "{id} isn't read in {own}");
        }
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
            assert_eq!(name(id, map_id), Some(expected), "{id} in {map_id}");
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
"""


if __name__ == "__main__":
    main()
