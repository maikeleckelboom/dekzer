"""Qualify sidebar resizing against the pointer with Waveform in the right dock.

The right dock holds a Waveform stored narrower than its operating width, the
case that jumped and clamped. A press alone must not move the edge. While the
button is held the edge follows the pointer, stops at the sidebar's limit, and
picks the pointer up again where it returns. Runs silently in a private
desktop at an ordinary and a narrow window. A two-column center at 800 px
also checks the visible Library divider with Queue folded, then restored.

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
from qualify_music_browser import click, close, panel, tabs, wait_for
from qualify_panel_constraints import control

# Pointer travel in logical pixels from the press, held throughout. Positive
# travel narrows the right dock, toward and past its limit. GPUI starts a
# drag on the first move beyond its 2 px threshold and applies moves from the
# next one, so the starting position is sent twice.
TRAVEL = [0, -1, -6, -6, -22, 10, 30, 10, 0, -40, 0]
START = 2


def folded_journey(exe, profile, root, output):
    # The browser and Waveform need 550 logical pixels side by side. At 800
    # the Library fits beside them, but the open Queue must fold.
    record = workspace(dict(
        center=split(0, [500, 300], tabs(browser(1, root, "tracks")), tabs(panel("waveform", 9))),
        left=docked("left", 180, panel("library", 2)),
        right=docked("right", 280, panel("queue", 3))))
    process = native.launch(exe, profile, record["layout"]["center"], "native", workspace=record)
    result = {}
    try:
        hwnd = wait_for(process, None, timeout=20)
        result["dpi"] = native.resize(hwnd, 800, 700)
        scale = result["dpi"] / 96
        wait_for(process, "Waveform")
        rows = native.named_controls(hwnd)
        viewport = control(rows, "Workspace panels", "Group")
        start = viewport["x"] + round(180 * scale) - 2
        y = viewport["y"] + round(180 * scale)
        # Compare displacements using the browser grid, independent of insets.
        def grid_left(rows):
            return control(rows, "Track list", "DataGrid")["x"] - control(rows, "Workspace panels", "Group")["x"]

        def sample():
            rows = native.named_controls(hwnd)
            assert not any(r["name"] == "Queue" and r["kind"] == "TabItem" for r in rows)
            return grid_left(rows)

        initial = sample()
        result.update(initial=initial, viewport=viewport, start=start)
        native.capture(hwnd, output / "folded-before.png")
        limit = viewport["width"] - round((550 + 180) * scale)
        assert limit > 32 * scale, (viewport, limit)
        observations = result["samples"] = []
        native.mouse(hwnd, 0x200, W.POINT(start, y), 0)
        native.mouse(hwnd, 0x201, W.POINT(start, y), 1)
        at = start
        try:
            for i, travel in enumerate([0, 5, 5, 32, 130, 170, 20]):
                at = start + round(travel * scale)
                native.mouse(hwnd, 0x200, W.POINT(at, y), 1)
                actual = sample() - initial
                expected = 0 if i == 1 else min(at - start, limit)
                observations.append(dict(travel=travel, actual=actual, expected=expected))
        finally:
            native.mouse(hwnd, 0x202, W.POINT(at, y), 0)
        result["released"] = sample() - initial
        native.capture(hwnd, output / "folded-800.png")
        assert all(abs(s["actual"] - s["expected"]) <= 2 for s in observations), observations
        assert abs(result["released"] - observations[-1]["expected"]) <= 2
        native.resize(hwnd, 1440, 900)
        wait_for(process, "Queue", role="TabItem")
        result["restored_tabs"] = native.tabs_shown(hwnd)
        restored = grid_left(native.named_controls(hwnd))
        assert abs(restored - initial - result["released"]) <= 2

        # Resize the window while the pointer still owns the divider. The
        # opposite dock folds, then the active seam resumes from the new layout.
        grip = start + restored - initial
        at = grip
        native.mouse(hwnd, 0x200, W.POINT(at, y), 0)
        native.mouse(hwnd, 0x201, W.POINT(at, y), 1)
        try:
            for travel in (6, 6, 22):
                at = grip + round(travel * scale)
                native.mouse(hwnd, 0x200, W.POINT(at, y), 1)
            before_fold = grid_left(native.named_controls(hwnd))
            assert abs(before_fold - restored - round(22 * scale)) <= 2
            native.resize(hwnd, 800, 700, move=False)
            folded = sample()
            at += round(4 * scale)
            native.mouse(hwnd, 0x200, W.POINT(at, y), 1)
            anchored = sample()
            at -= round(12 * scale)
            native.mouse(hwnd, 0x200, W.POINT(at, y), 1)
            followed = sample()
            result["active_fold"] = dict(before=restored, before_fold=before_fold, folded=folded,
                                         anchored=anchored, followed=followed)
            assert abs(anchored - folded) <= 2 and abs(followed - anchored + round(12 * scale)) <= 2
        finally:
            native.mouse(hwnd, 0x202, W.POINT(at, y), 0)
        native.resize(hwnd, 1440, 900, move=False)
        wait_for(process, "Queue", role="TabItem")
        final = grid_left(native.named_controls(hwnd))
        click(process, "Dekzer menu")
        click(process, "Undo Resize Sidebar")
        undone = grid_left(native.named_controls(hwnd))
        click(process, "Dekzer menu")
        click(process, "Redo Resize Sidebar")
        redone = grid_left(native.named_controls(hwnd))
        result["active_fold"].update(final=final, undone=undone, redone=redone)
        assert abs(final - restored) > 2 and abs(undone - restored) <= 2 and abs(redone - final) <= 2

    finally:
        (output / "folded.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
        close(process)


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
    folded_journey(exe, profile, root, output)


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
