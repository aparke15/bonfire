#!/usr/bin/env python3
"""Regenerates a game's place-name table for detected locations from the
game's own text (Elden Ring's has its own script, elden-ring-graces.py).

    python scripts/place-names.py sekiro --game "<Steam>/steamapps/common/Sekiro" \
        --smithbox <a Smithbox checkout>
    python scripts/place-names.py ds3 --game "<Steam>/steamapps/common/DARK SOULS III/Game" \
        --smithbox <a Smithbox checkout>
    python scripts/place-names.py ds1r --game "<Steam>/steamapps/common/DARK SOULS REMASTERED"
    python scripts/place-names.py ds2 --game "<Steam>/steamapps/common/Dark Souls II Scholar of the First Sin/Game"

Sekiro: writes savecore/src/detect/sekiro/places.rs from the English
PlaceName text (地名.fmg in msg/engus/item.msgbnd.dcx, inside Data1.bdt),
and notes sekiro.exe's file version in it.

Dark Souls III: writes savecore/src/detect/ds3/places.rs from the English
PlaceName text of the base game and both DLCs (地名.fmg, 地名_dlc1.fmg and
地名_dlc2.fmg in msg/engus/item_dlc2.msgbnd.dcx, inside Data1.bdt), and notes
DarkSoulsIII.exe's file version in it.

Dark Souls Remastered: writes savecore/src/detect/ds1r/places.rs from the
English Place_name_.fmg in msg/ENGLISH/item.msgbnd.dcx, which is loose in the
install, and notes DarkSoulsRemastered.exe's file version in it.

Dark Souls II: writes savecore/src/detect/ds2/places.rs from the English
mapname.fmg (/menu/text/english/mapname.fmg, inside GameDataEbl.bdt), and
notes DarkSoulsII.exe's file version in it. The archive's key ships with the
game, as GameDataKeyCode.pem. The original release and Scholar of the First
Sin have the same mapname.fmg, byte for byte, so one table serves both; pass
either install.

DS3's and Sekiro's archives are encrypted with keys the modding tools
publish. This script doesn't carry them: it reads them from a checkout of Smithbox
(https://github.com/vawser/Smithbox, GPL-3.0), from `ArchiveKeys.cs`. Sekiro's
files are compressed with Oodle, using the game's own oo2core_6_win64.dll,
and the file versions come from Windows, so this runs on Windows only.

Needs Python 3.10+ with `cryptography`.
"""

import argparse
import ctypes
import pathlib
import re
import string
import struct
import sys
import zlib

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.serialization import load_pem_public_key

ROOT = pathlib.Path(__file__).resolve().parent.parent


def archive_key(smithbox, dictionary, archive):
    """The RSA public key of `archive` in ArchiveKeys.cs's `dictionary`."""
    pem = r"(-----BEGIN RSA PUBLIC KEY-----.*?-----END RSA PUBLIC KEY-----)"
    pattern = rf'{dictionary} = new.*?\["{archive}"\]\s*=\s*@"{pem}"'
    for path in sorted(pathlib.Path(smithbox).rglob("ArchiveKeys.cs")):
        match = re.search(pattern, path.read_text(encoding="utf-8-sig"), re.S)
        if match:
            return load_pem_public_key(match.group(1).encode()).public_numbers()
    sys.exit(f"no ArchiveKeys.cs under {smithbox} has {dictionary}[{archive}]")


def file_version(path):
    """A Windows executable's file version, such as 1.6.0.0."""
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


def rsa_public_decrypt(data, key):
    size = (key.n.bit_length() + 7) // 8
    out = bytearray()
    for i in range(0, len(data), size):
        block = pow(int.from_bytes(data[i:i + size], "big"), key.e, key.n)
        out += block.to_bytes(size - 1, "big")
    return bytes(out)


def path_hash(path):
    """The 32-bit path hash of DS2's, DS3's and Sekiro's archives."""
    value = 0
    for char in path.lower():
        value = (value * 37 + ord(char)) & 0xFFFF_FFFF
    return value


def pem_key(path):
    """The RSA public key in a `.pem` file, as DS2 ships its archives' keys."""
    return load_pem_public_key(pathlib.Path(path).read_bytes()).public_numbers()


def archive_file(game, archive, key, path, header_size=40):
    """One file from <archive>.bdt, decrypted, and decompressed when it's a
    DCX. BHD5 file headers start with a 32-bit path hash, the padded size,
    the offset, and the SHA and AES-key offsets: 32 bytes in DS2. DS3's and
    Sekiro's are 40 bytes, ending with the unpadded size."""
    bhd = rsa_public_decrypt((game / f"{archive}.bhd").read_bytes(), key)
    assert bhd[:4] == b"BHD5", bhd[:16]
    wanted = path_hash(path)
    bucket_count, buckets = struct.unpack_from("<ii", bhd, 0x10)
    for bucket in range(bucket_count):
        count, at = struct.unpack_from("<ii", bhd, buckets + bucket * 8)
        for i in range(count):
            header = at + i * header_size
            name_hash, padded, offset, _, aes = struct.unpack_from("<Iiqqq", bhd, header)
            size = struct.unpack_from("<Q", bhd, header + 32)[0] if header_size == 40 else 0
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
            data = bytes(data[:size] if size else data)
            return dcx(data, game / "oo2core_6_win64.dll") if data[:4] == b"DCX\0" else data
    sys.exit(f"{path} isn't in {archive}")


def dcx(data, oodle_dll):
    """Decompresses a DCX container: zlib (DS3) or Oodle Kraken (Sekiro)."""
    assert data[:4] == b"DCX\0", data[:16]
    kind = data[0x28:0x2C]
    size, packed_size = struct.unpack_from(">II", data, 0x1C)
    packed = data[0x4C:0x4C + packed_size]
    if kind == b"DFLT":
        out = zlib.decompress(packed)
        assert len(out) == size, (len(out), size)
        return out
    if kind != b"KRAK":
        sys.exit(f"unexpected DCX compression {kind}")
    oodle = ctypes.WinDLL(str(oodle_dll))
    decompress = oodle.OodleLZ_Decompress
    decompress.restype = ctypes.c_int64
    decompress.argtypes = [ctypes.c_char_p, ctypes.c_int64, ctypes.c_void_p, ctypes.c_int64]
    decompress.argtypes += [ctypes.c_int] * 3 + [ctypes.c_void_p, ctypes.c_int64]
    decompress.argtypes += [ctypes.c_void_p] * 3 + [ctypes.c_int64, ctypes.c_int]
    # The same call now and then returns 0 for input it decompresses on the
    # next try (see elden-ring-graces.py), so try a few times.
    for _ in range(10):
        out = ctypes.create_string_buffer(size)
        got = decompress(packed, len(packed), out, size, 1, 0, 0, None, 0, None, None, None, 0, 3)
        if got == size:
            return out.raw
    sys.exit(f"Oodle couldn't decompress {size} bytes")


def utf16z(data, at):
    end = at
    while data[end:end + 2] != b"\0\0":
        end += 2
    return data[at:end].decode("utf-16-le")


def bnd3(data):
    """{name: data} for the files in a BND3 binder (DS1R's: 0x18-byte file
    headers with IDs, Shift JIS names and uncompressed sizes). A name that
    appears twice must have the same data both times."""
    assert data[:4] == b"BND3", data[:16]
    assert data[0x0C] == 0x74 and data[0x0D] == 0, f"unexpected BND3 format {data[0x0C]:#x}"
    files = {}
    for i in range(struct.unpack_from("<i", data, 0x10)[0]):
        _, size, offset, _, name_at, _ = struct.unpack_from("<B3xiIiIi", data, 0x20 + i * 0x18)
        name = data[name_at:data.index(b"\0", name_at)].decode("shift_jis").rsplit("\\", 1)[-1]
        file = data[offset:offset + size]
        if files.setdefault(name, file) != file:
            sys.exit(f"the binder has two different {name}")
    return files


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


def fmg(data):
    """{text ID: text} of an FMG: version 1 (DS1R, 32-bit offsets) or 2
    (DS3 and Sekiro, 64-bit offsets)."""
    version = data[2]
    assert version in (1, 2) and data[8] == 1, f"expected a UTF-16 FMG of version 1 or 2: {data[:12]}"
    group_count = struct.unpack_from("<i", data, 0x0C)[0]
    if version == 1:
        offsets = struct.unpack_from("<i", data, 0x14)[0]
        groups, group_format, offset_format = 0x1C, "<iii", "<i"
    else:
        offsets = struct.unpack_from("<q", data, 0x18)[0]
        groups, group_format, offset_format = 0x28, "<iiii", "<q"
    group_size, offset_size = struct.calcsize(group_format), struct.calcsize(offset_format)
    texts = {}
    for group in range(group_count):
        index, first, last = struct.unpack_from(group_format, data, groups + group * group_size)[:3]
        for k, text_id in enumerate(range(first, last + 1)):
            at = struct.unpack_from(offset_format, data, offsets + (index + k) * offset_size)[0]
            if at > 0:
                texts[text_id] = utf16z(data, at)
    return texts


def rust_string(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def write_table(out, template, names, **notes):
    """Writes `names` ({ID: name}) as the match arms of `template`'s
    `name()`. Runs of spaces in the game's text become one: Sekiro's says
    "Senpou Temple, Mt.  Kongo"."""
    rows = [f"        {place_id} => {rust_string(' '.join(name.split()))}," for place_id, name in sorted(names.items())]
    text = string.Template(template).substitute(count=len(names), rows="\n".join(rows), **notes)
    out.write_bytes(text.encode("utf-8"))
    print(f"wrote {len(names)} places to {out}", file=sys.stderr)


def sekiro(args):
    key = archive_key(needs_smithbox(args), "SekiroKeys", "Data1")
    version = file_version(args.game / "sekiro.exe")
    binder = bnd4(archive_file(args.game, "Data1", key, "/msg/engus/item.msgbnd.dcx"))
    names = {place_id: name for place_id, name in fmg(binder["地名.fmg"]).items() if name.strip()}
    write_table(ROOT / "savecore/src/detect/sekiro/places.rs", SEKIRO_TEMPLATE, names, version=version)


def needs_smithbox(args):
    if args.smithbox is None:
        sys.exit(f"{args.name}'s text is in an encrypted archive: pass --smithbox")
    return args.smithbox


def ds1r(args):
    version = file_version(args.game / "DarkSoulsRemastered.exe")
    binder = bnd3(dcx((args.game / "msg/ENGLISH/item.msgbnd.dcx").read_bytes(), None))
    names = {place_id: name for place_id, name in fmg(binder["Place_name_.fmg"]).items() if name.strip()}
    write_table(ROOT / "savecore/src/detect/ds1r/places.rs", DS1R_TEMPLATE, names, version=version)


def ds2(args):
    version = file_version(args.game / "DarkSoulsII.exe")
    key = pem_key(args.game / "GameDataKeyCode.pem")
    text = archive_file(args.game, "GameDataEbl", key, "/menu/text/english/mapname.fmg", header_size=32)
    names = {place_id: name for place_id, name in fmg(text).items() if name.strip()}
    write_table(ROOT / "savecore/src/detect/ds2/places.rs", DS2_TEMPLATE, names, version=version)


def ds3(args):
    key = archive_key(needs_smithbox(args), "DarkSouls3Keys", "Data1")
    version = file_version(args.game / "DarkSoulsIII.exe")
    binder = bnd4(archive_file(args.game, "Data1", key, "/msg/engus/item_dlc2.msgbnd.dcx"))
    names = {}
    for text in ("地名.fmg", "地名_dlc1.fmg", "地名_dlc2.fmg"):
        for place_id, name in fmg(binder[text]).items():
            if not name.strip():
                continue
            if names.get(place_id, name) != name:
                sys.exit(f"{text} renames place {place_id}: {names[place_id]!r} to {name!r}")
            names[place_id] = name
    write_table(ROOT / "savecore/src/detect/ds3/places.rs", DS3_TEMPLATE, names, version=version)


SEKIRO_TEMPLATE = """\
//! Sekiro place names by place ID (the u32 at `+0x32` of a profile
//! summary), from the game's own text: every name in its English PlaceName
//! text (地名.fmg). Generated by `scripts/place-names.py sekiro`; rerun it
//! rather than editing.
//!
//! They name areas, such as 1100 "Ashina Outskirts", not Sculptor's Idols.
//! An ID the text doesn't name (a mod, or a game update) gives no name.
//! Nothing here is copied from another save tool.
//!
//! Source: sekiro.exe $version, $count places.

/// The name of place `id`.
pub fn name(id: u32) -> Option<&'static str> {
    Some(match id {
$rows
        _ => return None,
    })
}
"""

DS1R_TEMPLATE = """\
//! Dark Souls Remastered place names by place ID (the u32 at `+0x34` of a
//! profile summary), from the game's own text: every name in its English
//! Place_name_.fmg. Generated by `scripts/place-names.py ds1r`; rerun it
//! rather than editing.
//!
//! They name areas, such as 1020 "Firelink Shrine" and 1201 "Darkroot
//! Basin", not bonfires. An ID the text doesn't name (a mod, or a game
//! update) gives no name. Nothing here is copied from another save tool.
//!
//! Source: DarkSoulsRemastered.exe $version, $count places.

/// The name of place `id`.
pub fn name(id: u32) -> Option<&'static str> {
    Some(match id {
$rows
        _ => return None,
    })
}
"""

DS2_TEMPLATE = """\
//! Dark Souls II place names by map ID (the u32 at `+0x4A` of a profile
//! summary, a decimal map number: 10040000 is `m10_04_00_00`), from the
//! game's own text: every name in its English mapname.fmg, which is the same
//! in the original release and Scholar of the First Sin. Generated by
//! `scripts/place-names.py ds2`; rerun it rather than editing.
//!
//! They name areas, such as 10040000 "Majula" and 10150000 "Aldia's Keep",
//! not bonfires. An ID the text doesn't name (a mod, or a game update) gives
//! no name. Nothing here is copied from another save tool.
//!
//! Source: DarkSoulsII.exe $version, $count places.

/// The name of place `id`.
pub fn name(id: u32) -> Option<&'static str> {
    Some(match id {
$rows
        _ => return None,
    })
}
"""

DS3_TEMPLATE = """\
//! Dark Souls III place names by place ID (the u32 at `+0x32` of a profile
//! summary), from the game's own text: every name in its English PlaceName
//! text for the base game and both DLCs (地名.fmg, 地名_dlc1.fmg and
//! 地名_dlc2.fmg). Generated by `scripts/place-names.py ds3`; rerun it rather
//! than editing.
//!
//! They name areas, such as 4005 "Firelink Shrine" and 5100 "The Ringed
//! City", not bonfires. An ID the text doesn't name (a mod, or a game update)
//! gives no name. Nothing here is copied from another save tool.
//!
//! Source: DarkSoulsIII.exe $version, $count places.

/// The name of place `id`.
pub fn name(id: u32) -> Option<&'static str> {
    Some(match id {
$rows
        _ => return None,
    })
}
"""

GAMES = {"ds1r": ds1r, "ds2": ds2, "ds3": ds3, "sekiro": sekiro}


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("name", choices=sorted(GAMES), help="the game whose table to write")
    parser.add_argument("--game", required=True, type=pathlib.Path, help="the game's install folder")
    parser.add_argument("--smithbox", type=pathlib.Path, help="a Smithbox checkout, for DS3's and Sekiro's archive keys")
    args = parser.parse_args()
    GAMES[args.name](args)


if __name__ == "__main__":
    main()
