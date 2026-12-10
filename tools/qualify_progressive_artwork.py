"""Sample a fixed native release cover while registering music and rescanning its owner."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback
import wave

import numpy as np
from PIL import Image

from capture_reference_workspaces import named_controls, split
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import click, close, panel, register_fixture, tabs, wait_for
from qualify_spectrum import print_window
from workspace_layout import LAYOUT_VERSION


TITLE = "0000 Magenta Reference"
MAGENTA = (240, 15, 160)
CYAN = (16, 215, 225)


def fixture(folder):
    folder.mkdir()
    with wave.open(str(folder / "image.wav"), "wb") as audio:
        audio.setparams((2, 2, 44100, 0, "NONE", ""))
        audio.writeframes(bytes(44100 * 4 * 2))
    (folder / "disc.cue").write_text(
        f'PERFORMER "Reference"\nTITLE "{TITLE}"\nFILE "image.wav" WAVE\n'
        'TRACK 01 AUDIO\nTITLE "First"\nINDEX 01 00:00:00\n', encoding="utf-8")
    cover = folder / "cover.jpg"
    Image.new("RGB", (480, 480), MAGENTA).save(cover, quality=98)
    return cover


def player(exe, profile, collection, location):
    def browser(identity, route, mode, query):
        current = dict(location=route, mode=mode, query=query, root=str(collection))
        return tabs(panel("browser", identity, current=current))
    center = split(0, [540, 740], browser(1, location, "tracks", ""),
                   browser(2, "Releases", "releases", TITLE))
    settings = dict(volume=0.0, layout=dict(version=LAYOUT_VERSION, center=center),
                    workspace=dict(active=1), window=dict(close_to_tray=False))
    (profile / "workspace-v1.json").write_text(json.dumps(settings), encoding="utf-8")
    with (profile / "native.log").open("ab") as log:
        return subprocess.Popen([exe], env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile),
                                RUST_BACKTRACE="1"), stdout=log, stderr=log)


def matches(image, rgb):
    return (np.abs(np.asarray(image, dtype=np.int16) - rgb) < 28).all(axis=2)


def reference_point(hwnd, output):
    row = until(lambda: next((row for row in named_controls(hwnd)
                if row["kind"] == "DataItem" and row["name"].startswith(TITLE + ", ")), None),
                message="reference release row")
    bounds = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(bounds), C.sizeof(bounds)):
        raise RuntimeError("Missing native frame bounds")
    x, y = row["x"] - bounds.left, row["y"] - bounds.top
    def locate():
        frame = print_window(hwnd)
        mask = matches(frame.crop((x, y, x + row["width"], y + row["height"])), MAGENTA)
        ys, xs = np.where(mask)
        if len(xs) > 40:
            frame.save(output)
            return x + int(np.median(xs)), y + int(np.median(ys))
    return until(locate, timeout=30, message="fixed reference cover on the Releases shelf")


def patch(frame, point):
    x, y = point
    return frame.crop((x - 2, y - 2, x + 3, y + 3))


def publication(app, db, collection, output):
    hwnd = wait_for(app)
    point = reference_point(hwnd, output / "before.png")
    click(app, "Panel menu")
    click(app, "Add Folder to Library")
    start = time.monotonic()
    sizes = set()
    samples = missing = tracks = next_read = 0
    finish = None
    with (output / "publication.csv").open("w", newline="") as stream:
        rows = csv.writer(stream)
        rows.writerow(["elapsed_s", "published_tracks", "reference_present"])
        while time.monotonic() - start < 420:
            now = time.monotonic()
            if now >= next_read:
                tracks, done = db.execute(
                    "SELECT (SELECT count(*) FROM tracks WHERE root_id=r.id AND present=1), "
                    "scanned_at FROM roots r WHERE path=?", (str(collection),)).fetchone() or (0, None)
                sizes.add(tracks)
                next_read = now + .25
                if done and finish is None:
                    finish = now + 3
            frame = print_window(hwnd)
            present = bool(matches(patch(frame, point), MAGENTA).all())
            if not present and not missing:
                frame.save(output / "first-loss.png")
            samples += 1
            missing += int(not present)
            rows.writerow([round(now - start, 3), tracks, present])
            if finish is not None and now >= finish:
                break
        else:
            raise RuntimeError("Collection did not finish publishing")
    frame.save(output / "published.png")
    result = dict(tracks=tracks, observed_sizes=len(sizes), samples=samples, missing=missing)
    (output / "publication.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    assert len(sizes) >= 3 and missing == 0, result


def replacement(app, cover, output):
    hwnd = wait_for(app)
    point = reference_point(hwnd, output / "original.png")

    def rescan():
        click(app, "Panel menu")
        click(app, "Rescan Collection")

    Image.new("RGB", (480, 480), CYAN).save(cover, quality=98)
    rescan()

    def refreshed():
        frame = print_window(hwnd)
        pixels = patch(frame, point)
        if matches(pixels, CYAN).all():
            frame.save(output / "replacement.png")
            return True
        if not matches(pixels, MAGENTA).all():
            frame.save(output / "replacement-gap.png")
            raise AssertionError("Displayed artwork disappeared before its replacement was ready")

    until(refreshed, timeout=30, message="replacement cover from the rescanned collection")
    cover.unlink()
    rescan()
    until(lambda: not matches(patch(print_window(hwnd), point), CYAN).any(),
          timeout=30, message="removed cover retired after rescan")
    settle = time.monotonic() + 1
    while time.monotonic() < settle:
        frame = print_window(hwnd)
        assert not matches(patch(frame, point), CYAN).any(), "Removed cover reappeared"
    frame.save(output / "removed.png")


def journey(args):
    verify_worker()
    folder = args.output / "reference"
    profile = args.output / "profile"
    profile.mkdir()
    cover = fixture(folder)
    register_fixture(args.qualification_exe, profile, folder)
    db = sqlite3.connect((profile / "dekzer-library.sqlite3").as_uri() + "?mode=ro", uri=True)
    try:
        root, = db.execute("SELECT id FROM roots WHERE path=?", (str(folder),)).fetchone()
        app = player(args.exe, profile, args.collection, dict(Folder=str(args.collection)))
        try:
            publication(app, db, args.collection, args.output)
        finally:
            close(app)
        app = player(args.exe, profile, folder, dict(Library=root))
        try:
            replacement(app, cover, args.output)
        finally:
            close(app)
    finally:
        db.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for argument in ("exe", "qualification_exe", "collection", "output"):
        parser.add_argument(argument, type=lambda s: Path(s).resolve())
    parser.add_argument("--worker", action="store_true")
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args)
        except Exception:
            (args.output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        if args.output == args.collection or args.collection in args.output.parents:
            parser.error("Choose an evidence directory outside the music collection")
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", __file__, *sys.argv[1:], "--worker"], 600)
