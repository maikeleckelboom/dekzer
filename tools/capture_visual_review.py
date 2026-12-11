"""Capture Dekzer's whole-application visual review in a silent, private desktop.

Seeds the reference fixture library, then opens complete compositions:
ordinary listening with a narrow Queue dock, release browsing, an artwork
workspace, an analytical workspace with horizontal and vertical waveforms,
several Music Browsers, the overview transport and Settings. Playback scenes
require an active silent transport. The absent-cover page is captured at rest.
Captures use an ordinary and a narrow window, and
listening also at every density. `--music <folder>` adds a composition that
browses that folder read-only, for realistic titles and artwork.

    python tools/capture_visual_review.py <dekzer.exe> <test.exe> <output> [--only a,b] [--music <folder>]
"""
import argparse
import json
import sqlite3
import sys
import time
import traceback
from pathlib import Path

from capture_interface import modified_key
from capture_reference_workspaces import (browser, capture, launch, named_controls, play, resize, seed,
                                          settings, split)
from private_desktop import run
from qualify_identities import until
from qualify_music_browser import click, close, panel, right_click, tabs, wait_for


def docked(placement, size, *children, active=0):
    group = dict(panel_name="TabPanel", children=list(children), info=dict(tabs=dict(active_index=active)))
    return dict(panel=group, placement=placement, size=size, open=True)


def compositions(root, expanded, music, albums):
    library_dock = docked("left", 232, panel("library", 2), panel("files", 3))
    queue_dock = docked("right", 280, panel("queue", 10), panel("history", 11))
    spaces = {
        "listening": dict(
            center=split(0, [900], tabs(browser(1, root, "tracks"))),
            left=library_dock, right=queue_dock),
        "releases": dict(
            center=split(0, [900], tabs(browser(1, root, "releases"))),
            left=library_dock, right=docked("right", 340, panel("artwork", 12), panel("queue", 10))),
        # A release page with artwork, and one without.
        "release": dict(
            center=split(0, [900], tabs(browser(1, root, "tracks", location=dict(
                Release=dict(root=root, id=albums["Live Set (CD1)"], title="Live Set"))))),
            left=library_dock, right=queue_dock),
        "absent": dict(
            center=split(0, [900], tabs(browser(1, root, "tracks", location=dict(
                Disc=dict(root=root, id=albums["Archive"], title="Archive"))))),
            left=library_dock, right=queue_dock),
        "browsers": dict(
            center=split(0, [520, 520],
                         tabs(browser(1, root, "tree", tree_expanded=expanded)),
                         split(1, [380, 300], tabs(browser(4, root, "tracks"), browser(5, root, "releases")),
                               tabs(panel("waveform", 6)))),
            left=library_dock, right=queue_dock),
        "analysis": dict(
            center=split(0, [520, 700],
                         split(1, [470, 260], tabs(browser(1, root, "tracks")),
                               tabs(panel("queue", 3), panel("listening-statistics", 4))),
                         split(1, [250, 480], tabs(panel("waveform", 5)),
                               split(0, [330, 300], tabs(panel("spectrogram", 6), panel("spectrum", 7)),
                                     tabs(panel("stereo-field", 8))))),
            left=library_dock),
        "vertical": dict(
            center=split(0, [760, 220], tabs(browser(1, root, "tracks")),
                         tabs(panel("waveform", 5, vertical=True))),
            left=library_dock, right=docked("right", 200, panel("waveform", 9, vertical=True, reverseTimeAxis=True))),
    }
    if music:
        location = dict(Folder=str(music))
        spaces["music"] = dict(
            center=split(0, [900], tabs(panel("browser", 1, current=dict(location=location, mode="tracks",
                                                                        query="")))),
            left=library_dock, right=docked("right", 300, panel("artwork", 12), panel("queue", 10)))
    return spaces


def workspace(space, timeline="slider", density="standard"):
    record = settings(space["center"])
    record["layout"]["left_dock"] = space.get("left")
    record["layout"]["right_dock"] = space.get("right")
    record["timeline"] = timeline
    record["appearance"] = dict(density=density)
    return record


def shoot(exe, output, profile, name, record, sizes, labels, results, fixture_root=None):
    process = launch(exe, profile, record["layout"]["center"], "native", workspace=record, fixture_root=fixture_root)
    try:
        hwnd = wait_for(process, None, timeout=20)
        time.sleep(1.5)
        for i, (width, height) in enumerate(sizes):
            results.setdefault("dpi", resize(hwnd, width, height))
            time.sleep(0.8)
            if i == 0:
                if name == "releases":
                    _, row = wait_for(process, "Live Set")
                    right_click(hwnd, row)
                    click(process, "Play Release")
                    results[f"{name}-played"] = "Live Set"
                elif name == "release":
                    label = until(lambda: next((c["name"] for c in named_controls(hwnd)
                                                if "Chapter 05" in c["name"] and c["kind"] == "DataItem"), None),
                                  message="Chapter 05 on the release page")
                    results[f"{name}-played"] = play(process, [label])
                elif labels:
                    results[f"{name}-played"] = play(process, labels)
                time.sleep(3.5)
            else:
                time.sleep(1.2)
            if labels or name == "releases":
                wait_for(process, "Pause", role="Button")
            capture(hwnd, output / f"{name}-{width}.png")
        return process, hwnd
    except BaseException:
        close(process)
        raise


FIXTURE = ["Chapter 05", "Chapter 02", "Opening Notes"]
WIDE, NARROW = (1440, 900), (1040, 700)


def journey(exe, test_exe, output, only, music):
    profile = output / "profile"
    root, expanded = seed(test_exe, profile)
    # Archive keeps no cover, so its release page shows the absent cover.
    archive = profile / "Reference Library" / "Archive"
    (archive / "cover.jpg").unlink()
    results = {}
    with sqlite3.connect(profile / "dekzer-library.sqlite3") as db:
        albums = dict(db.execute("SELECT title, id FROM discs WHERE root_id = ?", (root,)))
    spaces = compositions(root, expanded, music, albums)
    for name, space in spaces.items():
        if only and name not in only:
            continue
        # The absent-cover page is an idle artwork reference. The optional
        # music composition browses the supplied folder without playing it.
        labels = [] if name in {"releases", "absent", "music"} else FIXTURE
        process, hwnd = shoot(exe, output, profile, name, workspace(space), [WIDE, NARROW], labels, results,
                              fixture_root=music if name == "music" else None)
        if name == "listening":
            # Settings, entered and left with the physical layout in place.
            modified_key(hwnd, 0x11, 0xBC)
            time.sleep(1.0)
            resize(hwnd, *WIDE)
            time.sleep(0.8)
            capture(hwnd, output / "settings-1440.png")
            resize(hwnd, *NARROW)
            time.sleep(0.8)
            capture(hwnd, output / "settings-1040.png")
        close(process)
    if not only or "overview" in only:
        record = workspace(spaces["listening"], timeline="waveform")
        process, _ = shoot(exe, output, profile, "overview", record, [WIDE, NARROW], FIXTURE, results)
        close(process)
    if not only or "density" in only:
        for density in ["compact", "comfortable"]:
            record = workspace(spaces["listening"], density=density)
            process, _ = shoot(exe, output, profile, f"listening-{density}", record, [WIDE], FIXTURE, results)
            close(process)
    (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--only", default="")
    parser.add_argument("--music", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    only = [o for o in args.only.split(",") if o]
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output, only, args.music)
        except BaseException:
            (args.output / "capture-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        command = [sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
                   str(args.output), "--only", args.only, "--worker"]
        if args.music:
            command += ["--music", str(args.music)]
        run(command, 1200)
