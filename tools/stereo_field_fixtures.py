"""Write controlled stereo fixtures for Stereo Field qualification.

Each fixture is a 48 kHz, 32-bit float WAV with an exactly known channel
relationship. `--sequence` also writes one file that plays every fixture in
order, separated by 0.5 s of digital silence, for a single native session.

    python tools/stereo_field_fixtures.py <output folder> [--seconds 32] [--sequence] [--separate]
"""
import argparse
import json
from pathlib import Path

import numpy as np

RATE = 48000


def db(value):
    return 10 ** (value / 20)


def noise(rng, n):
    return rng.standard_normal(n) / 3.5


def band(x, low=None, high=None):
    """Zero-phase FFT band limit; identical on both channels where used."""
    spectrum = np.fft.rfft(x)
    hz = np.fft.rfftfreq(len(x), 1 / RATE)
    keep = np.ones_like(hz, dtype=bool)
    if low:
        keep &= hz >= low
    if high:
        keep &= hz < high
    return np.fft.irfft(spectrum * keep, len(x))


def kick(n, bpm, rng):
    """A mono hardcore-style kick: a pitch-swept sine with a distorted body."""
    out = np.zeros(n)
    period = int(RATE * 60 / bpm)
    length = int(0.22 * RATE)
    t = np.arange(length) / RATE
    phase = 2 * np.pi * (55 * t + (220 - 55) * 0.018 * (1 - np.exp(-t / 0.018)))
    body = np.tanh(3.2 * np.sin(phase)) * np.exp(-t / 0.11)
    for start in range(0, n - length, period):
        out[start:start + length] += body
    return out


def fixtures(seconds, seed=7):
    rng = np.random.default_rng(seed)
    n = int(seconds * RATE)
    t = np.arange(n) / RATE
    sine = np.sin(2 * np.pi * 440 * t)
    a = db(-6)
    wide_l, wide_r = noise(rng, n), noise(rng, n)
    common = noise(rng, n)
    impulses = np.zeros(n)
    impulses[:: int(RATE * 60 / 180)] = db(-3)
    low = np.sin(2 * np.pi * 70 * t) * db(-8)
    high_l = band(noise(rng, n), low=3000)
    high_r = band(noise(rng, n), low=3000)
    mid = band(noise(rng, n), low=300, high=2000)
    hats_l, hats_r = band(noise(rng, n), low=6000), band(noise(rng, n), low=6000)
    gate = (np.sin(2 * np.pi * 6 * t) > 0.6).astype(float)
    pad = np.sin(2 * np.pi * 220 * t + 0.8 * np.sin(2 * np.pi * 0.25 * t))
    dense_l = kick(n, 180, rng) * db(-2) + low * 0.6 + hats_l * gate * db(-14) + pad * db(-18)
    dense_r = kick(n, 180, rng) * db(-2) + low * 0.6 + hats_r * gate * db(-14) + np.roll(pad, 240) * db(-18)
    # Brick-wall style mastering: soft clip then a hard ceiling at -0.3 dBFS.
    ceiling = db(-0.3)
    dense_l = np.clip(np.tanh(1.8 * dense_l) / np.tanh(1.8), -ceiling, ceiling)
    dense_r = np.clip(np.tanh(1.8 * dense_r) / np.tanh(1.8), -ceiling, ceiling)
    return {
        "silence": (np.zeros(n), np.zeros(n)),
        "mono": (a * sine, a * sine),
        "left-only": (a * sine, np.zeros(n)),
        "right-only": (np.zeros(n), a * sine),
        "unequal": (a * sine, a * 0.5 * sine),
        "narrow": (a * (common + 0.15 * wide_l), a * (common + 0.15 * wide_r)),
        "wide": (a * wide_l, a * wide_r),
        "inverted": (a * sine, -a * sine),
        "quadrature": (a * sine, a * np.cos(2 * np.pi * 440 * t)),
        "transients": (impulses, impulses),
        "mono-bass-wide-highs": (low + db(-26) * high_l, low + db(-26) * high_r),
        "phase-by-frequency": (low + db(-12) * mid, low - db(-12) * mid),
        "dense-mastered": (dense_l, dense_r),
    }


def write(path, left, right):
    data = np.stack([left, right], axis=1).astype("<f4")
    header = b"RIFF" + (36 + data.nbytes).to_bytes(4, "little") + b"WAVEfmt "
    header += (16).to_bytes(4, "little") + (3).to_bytes(2, "little") + (2).to_bytes(2, "little")
    header += RATE.to_bytes(4, "little") + (RATE * 8).to_bytes(4, "little")
    header += (8).to_bytes(2, "little") + (32).to_bytes(2, "little")
    header += b"data" + data.nbytes.to_bytes(4, "little")
    path.write_bytes(header + data.tobytes())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path)
    parser.add_argument("--seconds", type=float, default=32)
    parser.add_argument("--sequence", action="store_true")
    parser.add_argument("--separate", action="store_true",
                        help="Write each fixture into its own folder, so folder playback never advances to another")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    made = fixtures(args.seconds)
    index = {}
    gap = np.zeros(RATE // 2)
    sequence_l, sequence_r, at = [], [], 0.0
    for name, (left, right) in made.items():
        folder = args.output / name if args.separate else args.output
        folder.mkdir(exist_ok=True)
        write(folder / f"{name}.wav", left, right)
        index[name] = round(at, 3)
        sequence_l += [left, gap]
        sequence_r += [right, gap]
        at += (len(left) + len(gap)) / RATE
    if args.sequence:
        write(args.output / "sequence.wav", np.concatenate(sequence_l), np.concatenate(sequence_r))
        (args.output / "sequence.json").write_text(json.dumps(index, indent=1))
    print(f"{len(made)} fixtures in {args.output}")


if __name__ == "__main__":
    main()
