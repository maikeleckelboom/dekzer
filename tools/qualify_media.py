"""Generate audio locally and compare complete interleaved PCM with FFmpeg and seek reads.

Usage: python tools/qualify_media.py path/to/inspect.exe NEW_OUTPUT_DIRECTORY
The output directory retains every fixture and a machine-readable report including failures.
"""
import argparse
import array
import json
import math
import shutil
import struct
from pathlib import Path
import subprocess
import sys
import wave


def run(args):
    return subprocess.run(args, capture_output=True, check=True)


def signal(path, channels, rate, count):
    with wave.open(str(path), "wb") as out:
        out.setparams((channels, 2, rate, count, "NONE", ""))
        data = array.array("h", (
            int(8192 * math.sin(i * (c + 11) / 67) + 1024 * math.sin(i * i / 100073))
            for i in range(count) for c in range(channels)))
        if sys.byteorder == "big":
            data.byteswap()
        out.writeframes(data.tobytes())


def floats(data):
    samples = array.array("f")
    samples.frombytes(data)
    if sys.byteorder == "big":
        samples.byteswap()
    return samples


def peak(a, b):
    if len(a) != len(b) or not a:
        raise ValueError(f"sample counts {len(a)} and {len(b)}")
    return max(abs(x-y) for x, y in zip(a, b, strict=True))


def compare(exe, path, channels, tolerance, stream=None, *, reference_map="0:a:0", presentation=None, seek_tolerance=None):
    args = [exe, path, "--pcm"]
    if stream is not None:
        args.extend(["--stream", str(stream)])
    result = run(args)
    samples = floats(result.stdout)
    ref = floats(run(["ffmpeg", "-v", "error", "-i", path, "-map",
                      reference_map,
                      "-f", "f32le", "-"]).stdout)
    # Some reference decoders emit the coded final packet beyond an MP4 edit.
    # The fixture has an authored two-second presentation at exactly 48 kHz.
    if presentation is not None:
        ref = ref[:presentation * channels]
    error = peak(samples, ref)
    seek_error = 0
    frames = len(samples) // channels
    for first in [0, frames-1, frames//4+3, 1, frames//2, frames-97]:
        count = min(257, frames-first)
        got = floats(run([*args, "--seek", str(first), "--frames", str(count)]).stdout)
        seek_error = max(seek_error, peak(got, samples[first*channels:(first+count)*channels]))
    seek_limit = tolerance if seek_tolerance is None else seek_tolerance
    return {"frames": frames, "referencePeak": error, "seekPeak": seek_error,
            "referenceLimit": tolerance, "seekLimit": seek_limit,
            "passed": error <= tolerance and seek_error <= seek_limit,
            "probe": result.stderr.decode(errors="replace").splitlines()}


def extra_cases(exe, root, report):
    def record(name, check):
        try:
            report[name] = check()
        except (ValueError, OSError, subprocess.CalledProcessError) as exc:
            detail = exc.stderr.decode(errors="replace") if getattr(exc, "stderr", None) else str(exc)
            report[name] = {"passed": False, "error": detail}
        print(name, report[name]["passed"], flush=True)

    def reject(path, diagnostic):
        proc = subprocess.run([exe, path], capture_output=True)
        message = proc.stderr.decode(errors="replace")
        return {"passed": proc.returncode != 0 and diagnostic in message, "expectedRejection": diagnostic,
                "probe": message.splitlines()}

    def ffmpeg(*args):
        run(["ffmpeg", "-v", "error", *args])

    # A Layer I frame has 32 stereo subband allocations, 12 scalefactor
    # bits for the two active subbands and 12 pairs of 2-bit samples.
    mp1 = root / "layer1.mp1"
    with mp1.open("wb") as out:
        for i in range(250):
            payload = bytes([0x11]) + bytes(31) + bytes([0x41, 0x01]) + bytes([(i*11)%256])*6
            out.write(bytes.fromhex("ffff4400") + payload.ljust(124, bytes(1)))
    record(mp1.name, lambda: compare(exe, mp1, 2, 0.0001))

    for channels, rate, codec, name in [(1, 44100, "flac", "mono.flac"),
                                       (6, 96000, "pcm_s24le", "surround.wav"),
                                       (2, 192000, "pcm_f64le", "high-rate.wav")]:
        original = root / f"source-{channels}-{rate}.wav"
        signal(original, channels, rate, rate//2)
        path = root / name
        ffmpeg("-i", original, "-channel_layout", {1:"mono", 2:"stereo", 6:"5.1"}[channels], "-c:a", codec, path)
        record(name, lambda: compare(exe, path, channels, 0))

    for name in ["extensionless", "wrong.txt"]:
        path = root / name
        shutil.copyfile(root / "audio.flac", path)
        record(name, lambda: compare(exe, path, 2, 0))

    video = ["-f", "lavfi", "-i", "color=blue:s=32x32:r=5:d=2"]
    path = root / "visual.mp4"
    ffmpeg(*video, "-i", root/"input.wav", "-map","0:v", "-map","1:a", "-c:v","mpeg4", "-c:a","aac", path)
    record(path.name, lambda: compare(exe, path, 2, 0.00001, presentation=96000, seek_tolerance=0.01))
    path = root / "visual.webm"
    ffmpeg(*video, "-i", root/"input.wav", "-map","0:v","-map","1:a","-c:v","libvpx","-c:a","libopus", path)
    record(path.name, lambda: compare(exe, path, 2, 0.001))
    path = root / "alternate.m4a"
    ffmpeg("-i", root/"input.wav", "-i", root/"mono.flac", "-map","0:a","-map","1:a","-c:a","alac", path)
    record("alternate-stream-1", lambda: compare(exe, path, 2, 0, 1))
    record("alternate-stream-2", lambda: compare(exe, path, 1, 0, 2, reference_map="0:a:1"))

    def artwork():
        path = root / "tagged.flac"
        cover = root / "cover.png"
        ffmpeg("-f","lavfi","-i","color=red:s=32x32","-frames:v","1",cover)
        ffmpeg("-i", root/"audio.flac", "-i",cover,
               "-map","0:a", "-map","1:v", "-c","copy",
               "-disposition:v","attached_pic","-metadata","title=Fixture title","-metadata","artist=Fixture artist", path)
        import re
        result = run([exe, path, "--tags", "--frames", "1"]).stderr.decode()
        size = re.search(r"cover_bytes=(\d+)", result)
        return {"passed": 'title=Some("Fixture title") artist=Some("Fixture artist")' in result
                and size is not None and int(size[1])>0, "probe": result.splitlines()}
    record("flac-tags-and-cover", artwork)

    path = root / "video-only.mp4"
    ffmpeg(*video, "-c:v","mpeg4", path)
    record(path.name, lambda: reject(path, "No audio stream"))
    path = root / "quicktime-alac.mov"
    ffmpeg("-i", root/"input.wav", "-c:a","alac", path)
    record(path.name, lambda: reject(path, "No audio stream"))
    path = root / "short.w64"
    path.write_bytes((root/"audio.w64").read_bytes()[:-11])
    record(path.name, lambda: reject(path, "Truncated"))
    path = root / "corrupt.wv"
    path.write_bytes((root/"audio.wv").read_bytes()[:1000])
    record(path.name, lambda: reject(path, "UnexpectedEof"))
    path = root / "checksum.wv"
    damaged = bytearray((root/"audio.wv").read_bytes())
    damaged[28] ^= 1
    path.write_bytes(damaged)
    record(path.name, lambda: reject(path, "checksum mismatch"))
    path = root / "unsupported.mp3"
    path.write_bytes(b"This is not audio."*128)
    record(path.name, lambda: reject(path, "no suitable format"))
    path = root / "broadcast.bw64"
    data = (root/"rf64.wav").read_bytes()
    path.write_bytes(b"BW64" + data[4:])
    record(path.name, lambda: compare(exe, path, 2, 0))

    def large():
        # Seek across a 4 GiB data extent without allocating or decoding the gap.
        import os
        path = root / "sparse.rf64"
        size = 2**32 + 8192
        header = (b"RF64" + bytes([255])*4 + b"WAVEds64" + struct.pack("<IQQQI",28, size+72,size,size//2,0)
                  + b"fmt " + struct.pack("<IHHIIHH",16,1,1,48000,96000,2,16) + b"data" + bytes([255])*4)
        path.touch()
        if os.name == "nt":
            run(["fsutil","sparse","setflag", path])
        with path.open("r+b") as f:
            f.write(header)
            f.seek(len(header)+size-2)
            f.write(struct.pack("<h",12345))
        got = run([exe,path,"--seek",str(size//2-1),"--pcm"]).stdout
        return {"passed": got == struct.pack("<f",12345/32768), "fileBytes": path.stat().st_size}
    record("rf64-over-4gib", large)


def smoke_fixtures(root):
    """Regenerate the small versioned inputs used by cargo test."""
    import tempfile

    root.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as scratch:
        source = Path(scratch) / "signal.wav"
        signal(source, 1, 48000, 38400)
        for name, codec, options in [
            ("edit.m4a", "aac", []), ("coded.aac", "aac", []),
            ("headerless.mp3", "libmp3lame", ["-q:a", "4", "-write_xing", "0"]),
            ("lowrate.mp3", "libmp3lame", ["-ar", "24000", "-q:a", "4", "-write_xing", "0"]),
            ("lossless.wv", "wavpack", []), ("granules.opus", "libopus", []),
            ("blocks.webm", "libopus", []),
        ]:
            run(["ffmpeg", "-v", "error", "-y", "-i", source, "-map_metadata", "-1",
                 "-c:a", codec, *options, root / name])
        for name, codec, options in [
            ("identified.mka", "ac3", []), ("unqualified.mka", "aac", []),
            ("linear.rf64", "pcm_s16le", ["-rf64", "always", "-f", "wav"]),
            ("linear.w64", "pcm_s16le", []),
        ]:
            run(["ffmpeg", "-v", "error", "-y", "-i", source, "-t", "0.032", "-c:a", codec, *options, root / name])
        rf64 = (root / "linear.rf64").read_bytes()
        (root / "linear.bw64").write_bytes(b"BW64" + rf64[4:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--smoke-fixtures", type=Path)
    parser.add_argument("consumer", nargs="?", type=Path)
    parser.add_argument("output", nargs="?", type=Path)
    args = parser.parse_args()
    if args.smoke_fixtures:
        smoke_fixtures(args.smoke_fixtures)
        return 0
    if not args.consumer or not args.output:
        parser.error("provide a consumer and output directory")
    args.output.mkdir(parents=True, exist_ok=False)
    source = args.output / "input.wav"
    signal(source, 2, 48000, 96000)
    cases = [
        ("pcm.wave", "pcm_s16le", ["-f", "wav"], 0),
        ("float.wav", "pcm_f32le", [], 0),
        ("bwf.wav", "pcm_s24le", ["-write_bext", "1"], 0),
        ("ima.wav", "adpcm_ima_wav", [], 0.0015),
        ("ms.wav", "adpcm_ms", [], 0.001),
        ("audio.aiff", "pcm_s24be", [], 0),
        ("audio.aifc", "pcm_s16le", ["-f", "aiff"], 0),
        ("audio.flac", "flac", [], 0),
        ("audio.oga", "flac", ["-f", "ogg"], 0),
        ("audio.mp2", "mp2", [], 0.002),
        ("audio.mp3", "libmp3lame", [], 0.00001),
        ("vbr.mp3", "libmp3lame", ["-q:a", "3", "-write_xing", "0"], 0.00001),
        ("apple.m4a", "alac", [], 0),
        ("aac.m4b", "aac", ["-f", "mp4"], 0.00001),
        ("audio.aac", "aac", ["-f", "adts"], 0.00001),
        ("audio.mov", "aac", [], 0.00001),
        ("audio.opus", "libopus", [], 0.001),
        ("audio.ogg", "libvorbis", [], 0.001),
        ("apple.caf", "alac", [], 0),
        ("linear.caf", "pcm_s16be", [], 0),
        ("audio.mka", "flac", [], 0),
        ("audio.webm", "libopus", [], 0.001),
        ("audio.au", "pcm_s16be", [], 0),
        ("audio.w64", "pcm_s24le", [], 0),
        ("rf64.wav", "pcm_s24le", ["-rf64", "always"], 0),
        ("audio.wv", "wavpack", [], 0),
    ]
    report = {}
    for name, codec, options, tolerance in cases:
        path = args.output / name
        try:
            run(["ffmpeg", "-v", "error", "-i", source, "-c:a", codec, *options, path])
            report[name] = compare(args.consumer, path, 2, tolerance,
                                   presentation=96000 if path.suffix in {".m4a", ".m4b", ".mov"} else None,
                                   seek_tolerance=0.01 if codec == "aac" else tolerance)
        except (ValueError, subprocess.CalledProcessError) as err:
            detail = err.stderr.decode(errors="replace") if isinstance(err, subprocess.CalledProcessError) else str(err)
            report[name] = {"passed": False, "error": detail}
        print(name, report[name]["passed"], flush=True)
    extra_cases(args.consumer, args.output, report)
    (args.output / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    return int(any(not row["passed"] for row in report.values()))


if __name__ == "__main__":
    sys.exit(main())
