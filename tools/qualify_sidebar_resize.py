"""Qualify sidebar resizing against the pointer with Waveform in the right dock.

The right dock holds a Waveform stored narrower than its operating width, the
case that jumped and clamped. A press alone must not move the edge. While the
button is held the edge follows the pointer, stops at the sidebar's limit, and
picks the pointer up again where it returns. Runs silently in a private
desktop at an ordinary and a narrow window.

    python tools/qualify_sidebar_resize.py <dekzer.exe> <test.exe> <output>
"""
import argparse
import json
import sys
import traceback
from pathlib import Path

from ctypes import wintypes as W

import capture_reference_workspaces as native
from capture_reference_workspaces import browser, seed, split
from capture_visual_review import docked, workspace
from private_desktop import run
from qualify_music_browser import close, panel, tabs, wait_for
from qualify_panel_constraints import control

# Pointer travel in logical pixels from the press, held throughout. Positive
# travel narrows the right dock, toward and past its limit. GPUI starts a
# drag on the first move beyond its 2 px threshold and applies moves from the
# next one, so the starting position is sent twice.
TRAVEL = [0, -1, -6, -6, -22, 10, 30, 10, 0, -40, 0]
START = 2


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, _ = seed(test_exe, profile)
    record = workspace(dict(
        center=split(0, [900], tabs(browser(1, root, "tracks"))),
        left=docked("left", 232, panel("library", 2), panel("files", 3)),
        right=docked("right", 200, panel("waveform", 9))))
    process = native.launch(exe, profile, record["layout"]["center"], "native", workspace=record)
    result = {"cases": []}
    failures = []
    try:
        hwnd = wait_for(process, None, timeout=20)
        for width, height in [(1440, 900), (1040, 700)]:
            dpi = native.resize(hwnd, width, height)
            physical = max(dpi, native.SYSTEM_DPI) / 96
            result["dpi"] = dpi

            def edge():
                return control(native.named_controls(hwnd), "Waveform", "TabItem")["x"]

            wait_for(process, "Waveform")
            initial = edge()
            rows = native.named_controls(hwnd)
            viewport = control(rows, "Workspace panels", "Group")
            y = viewport["y"] + round(240 * physical)
            start = initial
            native.mouse(hwnd, 0x200, W.POINT(start, y), 0)
            native.mouse(hwnd, 0x201, W.POINT(start, y), 1)
            samples = []
            at = start
            try:
                for travel in TRAVEL:
                    at = start + round(travel * physical)
                    native.mouse(hwnd, 0x200, W.POINT(at, y), 1)
                    samples.append(dict(travel=travel, pointer=at, actual=edge()))
            finally:
                native.mouse(hwnd, 0x202, W.POINT(at, y), 0)
            released = edge()
            # The rightmost edge reached is the dock's limit. Everywhere else
            # the edge is exactly where the pointer took it.
            limit = max(s["actual"] for s in samples)
            for i, s in enumerate(samples):
                s["expected"] = min(initial + s["pointer"] - start, limit)
                if i == START:
                    # The move that starts the drag leaves the edge in place.
                    s["expected"] = initial
                s["error"] = s["actual"] - s["expected"]
                if abs(s["error"]) > 2:
                    failures.append(f"{width}: travel {s['travel']}")
            result["cases"].append(dict(window=[width, height], initial=initial, limit=limit,
                                        samples=samples, released=released))
            if abs(released - samples[-1]["expected"]) > 2:
                failures.append(f"{width}: release moved the edge")
            (output / "tracking.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    finally:
        (output / "tracking.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
        close(process)
    if failures:
        raise AssertionError(", ".join(failures))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("exe", "test_exe", "output"):
        parser.add_argument(arg, type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output)
        except Exception:
            (args.output / "error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 240)
