#!/usr/bin/env python3
"""Writes the sounds the desktop app plays after a quicksave, a quickload, a
quitout and a failure, into saveui/assets/sounds/. The app embeds the files
(saveui/src/notify.rs), so commit them with any change made here.

    python scripts/quick-sounds.py           # write the four .wav files
    python scripts/quick-sounds.py --check   # compare them with this script and describe them

Everything is synthesized here from sine waves, with the standard library
only, so the files are the project's own and the same on every machine.

The four are told apart by shape, not only by pitch, so each is recognizable
without the others for comparison:

    quicksave   two bright notes going up (E5, B5)
    quickload   three bright notes going down (A5, E5, A4)
    quitout     one soft note sliding down an octave (C5 to C4)
    failure     the same low, hollow note twice (A3)

All are under a third of a second and peak at PEAK of full scale, to sit
under game audio.
"""

import argparse
import math
import struct
import sys
from pathlib import Path

RATE = 44_100
# Peak level as a fraction of full scale (about -12 dBFS).
PEAK = 0.25
OUT_DIR = Path(__file__).resolve().parent.parent / "saveui" / "assets" / "sounds"

# Relative levels of the harmonics: a soft bell, and a hollow tone with only
# odd harmonics for the failure.
BELL = (1.0, 0.25, 0.08)
HOLLOW = (1.0, 0.0, 0.45, 0.0, 0.2)


def note(start, length, freq, harmonics, *, attack=0.006, decay=0.07, end_freq=None, level=1.0):
    """One note as (first sample index, samples). It fades in over `attack`
    seconds, dies away with time constant `decay` and fades out over its last
    15 ms, so it neither starts nor ends with a click. With `end_freq`, the
    pitch slides there over the note's length (evenly in musical terms)."""
    count = round(length * RATE)
    release = round(0.015 * RATE)
    samples = []
    phase = 0.0
    for i in range(count):
        t = i / RATE
        current = freq if end_freq is None else freq * (end_freq / freq) ** (i / count)
        phase += 2 * math.pi * current / RATE
        value = sum(h * math.sin(phase * (n + 1)) for n, h in enumerate(harmonics))
        envelope = math.exp(-t / decay)
        if t < attack:
            envelope *= 0.5 - 0.5 * math.cos(math.pi * t / attack)
        if count - i <= release:
            envelope *= 0.5 - 0.5 * math.cos(math.pi * (count - i) / release)
        samples.append(level * value * envelope)
    return round(start * RATE), samples


def mix(notes):
    """Sums the notes and scales the result to PEAK, as 16-bit samples."""
    total = max(start + len(samples) for start, samples in notes)
    out = [0.0] * total
    for start, samples in notes:
        for i, value in enumerate(samples):
            out[start + i] += value
    scale = PEAK * 32767 / max(abs(value) for value in out)
    return [round(value * scale) for value in out]


def sounds():
    return {
        "quicksave": mix([
            note(0.00, 0.14, 659.26, BELL),
            note(0.09, 0.17, 987.77, BELL),
        ]),
        "quickload": mix([
            note(0.00, 0.12, 880.00, BELL),
            note(0.08, 0.12, 659.26, BELL),
            note(0.16, 0.14, 440.00, BELL),
        ]),
        "quitout": mix([
            note(0.00, 0.28, 523.25, (1.0, 0.15), attack=0.03, decay=0.11, end_freq=261.63),
        ]),
        "failure": mix([
            note(0.00, 0.10, 220.00, HOLLOW, decay=0.06),
            note(0.14, 0.12, 220.00, HOLLOW, decay=0.06),
        ]),
    }


def wav(samples):
    """A canonical 44-byte-header WAV file: 16-bit mono PCM."""
    data = struct.pack(f"<{len(samples)}h", *samples)
    header = struct.pack(
        "<4sI4s4sIHHIIHH4sI",
        b"RIFF", 36 + len(data), b"WAVE",
        b"fmt ", 16, 1, 1, RATE, RATE * 2, 2, 16,
        b"data", len(data),
    )
    return header + data


def loudest_pitch(samples):
    """The strongest frequency between 100 and 2000 Hz, to the nearest 5 Hz."""
    def power(freq):
        step = 2 * math.pi * freq / RATE
        re = sum(value * math.cos(step * i) for i, value in enumerate(samples))
        im = sum(value * math.sin(step * i) for i, value in enumerate(samples))
        return re * re + im * im
    return max(range(100, 2001, 5), key=power)


def describe(name, samples):
    peak = max(abs(value) for value in samples) / 32767
    rms = math.sqrt(sum(value * value for value in samples) / len(samples)) / 32767
    print(f"{name}: {len(samples) / RATE * 1000:.0f} ms, "
          f"peak {20 * math.log10(peak):.1f} dBFS, average {20 * math.log10(rms):.1f} dBFS")
    window = round(0.04 * RATE)
    pitches = []
    for start in range(0, len(samples) - window + 1, window):
        chunk = samples[start:start + window]
        level = math.sqrt(sum(value * value for value in chunk) / window) / 32767
        pitches.append(f"{loudest_pitch(chunk)}" if level > 0.004 else "-")
    print(f"    strongest pitch per 40 ms (Hz): {' '.join(pitches)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true",
                        help="don't write; fail if a file differs from this script, and describe each")
    args = parser.parse_args()

    stale = []
    for name, samples in sounds().items():
        path = OUT_DIR / f"{name}.wav"
        content = wav(samples)
        if args.check:
            if not path.is_file() or path.read_bytes() != content:
                stale.append(path)
            describe(name, samples)
        else:
            OUT_DIR.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
            print(f"wrote {path} ({len(content)} bytes)")
    if stale:
        sys.exit("out of date, run without --check: " + ", ".join(str(path) for path in stale))


if __name__ == "__main__":
    main()
