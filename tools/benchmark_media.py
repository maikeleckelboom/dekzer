"""Compare two optimized Windows test executables on the same mix and full-CD fixtures."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import subprocess
import time


def generate(directory):
    directory.mkdir(parents=True, exist_ok=False)
    for name, frequency, rate, seconds, precision in [
            ("mix", 311, 96000, 600, "s32"), ("disc", 487, 44100, 4440, "s16")]:
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                        f"sine=frequency={frequency}:sample_rate={rate}:duration={seconds}",
                        "-ac", "2", "-sample_fmt", precision, "-c:a", "flac", directory/f"{name}.flac"], check=True)
    cue = ['FILE "disc.flac" WAVE']
    for i in range(15):
        cue.extend([f"  TRACK {i+1:02} AUDIO", f"    INDEX 01 {i*5:02}:00:00"])
    (directory/"disc.cue").write_text("\n".join(cue)+"\n", encoding="ascii")


class Memory(C.Structure):
    _fields_ = [("cb", W.DWORD), ("faults", W.DWORD)] + [
        (name, C.c_size_t) for name in ("peak", "working", "peak_paged", "paged", "peak_nonpaged",
                                        "nonpaged", "pagefile", "peak_pagefile")]


def observe(executable, test, source, log):
    env = dict(os.environ, DEKZER_MEDIA_BENCH_SOURCE=str(source), DEKZER_WAVE_BASELINE_SOURCE=str(source),
               DEKZER_WAVE_BASELINE_DETAIL="1")
    begin = time.perf_counter()
    peak = 0
    with log.open("xb") as output:
        proc = subprocess.Popen([executable, test, "--ignored", "--nocapture"], env=env,
                                stdout=output, stderr=subprocess.STDOUT)
        handle = W.HANDLE(int(proc._handle))
        while proc.poll() is None:
            mem = Memory()
            mem.cb = C.sizeof(mem)
            if C.windll.psapi.GetProcessMemoryInfo(handle, C.byref(mem), mem.cb):
                peak = max(peak, mem.peak)
            time.sleep(0.01)
        times = [W.FILETIME() for _ in range(4)]
        if not C.windll.kernel32.GetProcessTimes(handle, *(C.byref(t) for t in times)):
            raise C.WinError()
        cpu_ms = sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:])/10000
    result = log.read_text(encoding="utf-8", errors="replace")
    if proc.returncode or "1 passed;" not in result:
        raise RuntimeError(f"Benchmark failed or was missing. See {log}")
    rows = [s for s in result.splitlines() if s.startswith(("open_us", "cold,", "warm,"))]
    return dict(wallMs=round(1000*(time.perf_counter()-begin)), cpuMs=round(cpu_ms), peakBytes=peak, rows=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("candidate", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("fixtures", type=lambda p: Path(p).resolve())
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    args = parser.parse_args()
    if not args.fixtures.exists():
        generate(args.fixtures)
    args.output.mkdir(parents=True, exist_ok=False)
    report = {}
    for i, (test, source) in enumerate([("media_worker_costs", "mix.flac")]*3 + [
            ("timeline_waveform_baseline","mix.flac"), ("timeline_waveform_baseline","disc.cue")]):
        builds = [("baseline", args.baseline), ("candidate", args.candidate)]
        for label, executable in builds[::1 if i%2 == 0 else -1]:
            key = f"{i}-{label}-{source}"
            report[key] = observe(executable, test, args.fixtures/source, args.output/f"{key}.log")
            print(key, report[key]["wallMs"], flush=True)
    (args.output/"report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
