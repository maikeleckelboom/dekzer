"""Open supplied assets in isolated, silent Windows players and observe native playback."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys
import time
import traceback

from libtest import check_one
from private_desktop import run
from qualify_music_browser import close, wait_for
from qualify_spectrum import screenshot


class Memory(C.Structure):
    _fields_ = [("size", W.DWORD), ("faults", W.DWORD)] + [
        (name, C.c_size_t) for name in ("peak", "working", "peak_paged", "paged", "peak_nonpaged",
                                        "nonpaged", "pagefile", "peak_pagefile")]


def measure(exe, asset, directory):
    directory.mkdir()
    trace = directory / "trace.csv"
    (directory / "workspace-v1.json").write_text(
        json.dumps({"window": {"close_to_tray": False}}), encoding="utf-8")
    env = dict(os.environ, DEKZER_PROFILE_DIR=str(directory), DEKZER_PLAYBACK_TRACE=str(trace))
    with (directory / "native.log").open("wb") as log:
        started = time.monotonic()
        app = subprocess.Popen([exe, "--qualify-silent", asset], env=env, stdout=log, stderr=log)
        try:
            hwnd = wait_for(app)
            window_ms = round((time.monotonic()-started)*1000)
            rows = []
            deadline = started + 18
            while time.monotonic() < deadline and app.poll() is None:
                if trace.is_file():
                    with trace.open(encoding="utf-8") as f:
                        rows = list(csv.DictReader(f))
                    if len(rows) >= 3 and any(int(row["packets"]) for row in rows):
                        break
                time.sleep(0.1)
            active = [r for r in rows if int(r["packets"]) and int(r["callbacks"]) > 0]
            if not active:
                raise RuntimeError(f"No simultaneous decoding and render callbacks for {asset.name}")
            errors = sum(int(r[key]) for key in ["device_errors","decode_errors"] for r in rows)
            if errors:
                raise RuntimeError(f"{errors} playback errors for {asset.name}")
            screenshot(hwnd, directory / "window.png", attempts=3)
            mem = Memory()
            mem.size = C.sizeof(mem)
            handle = W.HANDLE(int(app._handle))
            if not C.windll.psapi.GetProcessMemoryInfo(handle, C.byref(mem), mem.size):
                raise C.WinError()
            times = [W.FILETIME() for _ in range(4)]
            if not C.windll.kernel32.GetProcessTimes(handle, *(C.byref(t) for t in times)):
                raise C.WinError()
            cpu = sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 10000
            result = dict(file=asset.name, dpi=C.windll.user32.GetDpiForWindow(hwnd), windowMs=window_ms,
                        firstRenderTraceMs=int(active[0]["ms"]),
                        packets=sum(int(r["packets"]) for r in rows), errors=errors, peakWorkingBytes=mem.peak,
                        processCpuMs=round(cpu), observationMs=round((time.monotonic()-started)*1000))
        finally:
            close(app)
        saved = json.loads((directory/"workspace-v1.json").read_text(encoding="utf-8"))["queue"]
        queue = saved["queue"]
        selected = queue["entries"][queue["current"]]["track"]
        if Path(selected["source"]) != asset or saved["position"] <= 0:
            raise RuntimeError(f"The saved transport did not advance on {asset.name}")
        result["positionMs"] = round(saved["position"]*1000)
        result["detectedFormat"] = selected.get("detected_format")
        return result


def navigation(test_exe, asset, profile):
    profile.mkdir()
    folder = profile / "Media"
    folder.mkdir()
    target = folder / asset.name
    shutil.copyfile(asset, target)
    env = dict(os.environ, DEKZER_PROFILE_DIR=str(profile), DEKZER_EXPLICIT_FIXTURE=str(target))
    for phase in ["drop", "restart"]:
        with (profile / f"{phase}.log").open("wb") as log:
            subprocess.run([test_exe, "--ignored", "--exact",
                            "workspace::shell::media_tests::explicit_drop_navigation_and_restart",
                            "--nocapture"], check=True, timeout=40, env=env, stdout=log, stderr=log)
        check_one((profile / f"{phase}.log").read_text(encoding="utf-8", errors="replace"),
                  "workspace::shell::media_tests::explicit_drop_navigation_and_restart", test_exe)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("files", nargs="+", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--navigation-test", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not args.worker:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], (130 if args.navigation_test else 45)*len(args.files))
        print((args.output / "report.json").read_text(encoding="utf-8"))
        return
    args.output.mkdir(parents=True, exist_ok=False)
    report = []
    try:
        for i, asset in enumerate(args.files):
            report.append(measure(args.exe, asset, args.output / str(i)))
            if args.navigation_test:
                navigation(args.navigation_test, asset, args.output / f"navigation-{i}")
                report[-1]["dropAndRestart"] = True
            (args.output / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    except Exception:
        (args.output / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
        raise


if __name__ == "__main__":
    main()
