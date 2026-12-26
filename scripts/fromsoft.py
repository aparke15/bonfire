"""The FromSoftware file formats that elden-ring-graces.py and place-names.py
both read, and the Rust strings they write."""

import ctypes
import struct
import sys
import zlib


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


def rsa_public_decrypt(data, key):
    size = (key.n.bit_length() + 7) // 8
    out = bytearray()
    for i in range(0, len(data), size):
        block = pow(int.from_bytes(data[i:i + size], "big"), key.e, key.n)
        out += block.to_bytes(size - 1, "big")
    return bytes(out)


def dcx(data, oodle_dll):
    """Decompresses a DCX container (zstd, deflate or Oodle Kraken)."""
    assert data[:4] == b"DCX\0", data[:16]
    kind = data[0x28:0x2C]
    size, packed_size = struct.unpack_from(">II", data, 0x1C)
    packed = data[0x4C:0x4C + packed_size]
    if kind == b"ZSTD":
        import zstandard  # only Elden Ring's regulation.bin needs it

        return zstandard.ZstdDecompressor().decompress(packed, max_output_size=size)
    if kind == b"DFLT":
        out = zlib.decompress(packed)
        assert len(out) == size, (len(out), size)
        return out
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


def rust_string(text):
    assert text.isprintable(), repr(text)
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'
