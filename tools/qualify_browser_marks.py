"""Measure track listing and page work during playback heart clicks on a private desktop."""
import argparse
import csv
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from private_desktop import run, verify_worker
from qualify_music_browser import close, launch, profile, wait_for
from qualify_spectrum import click_control, screenshot


def samples(trace):
    with trace.open(newline="") as stream:
        return list(csv.DictReader(stream))


def exercise(exe, test_exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run([test_exe, "--exact", "--ignored", "browser::tree::tests::seed_music_presentation"],
                   env=dict(os.environ, DISQRO_BROWSER_FIXTURE=str(output)), check=True)
    root = int((output / "presentation-root.txt").read_text())
    database = output / "library.sqlite3"
    trace = output / "playback.csv"
    os.environ["DISQRO_PLAYBACK_TRACE"] = str(trace)
    settings = profile(root, 540, query="title:Opening")
    panes = settings["layout"]["center"]["children"]
    with sqlite3.connect(f"{database.as_uri()}?mode=ro", uri=True) as db:
        playlist, = db.execute("SELECT id FROM playlists WHERE name = 'Evening Session'").fetchone()
        track, = db.execute("SELECT id FROM tracks WHERE title = 'Opening Notes'").fetchone()
        panes[2]["children"][0]["info"]["panel"]["state"]["current"]["location"] = {"Playlist": playlist}

        def liked():
            return bool(db.execute("SELECT 1 FROM likes WHERE track_id = ?", (track,)).fetchone())

        initial = liked()
        process = launch(exe, output, settings)
        try:
            hwnd, title = wait_for(process, "Opening Notes")
            click_control(hwnd, title)
            click_control(hwnd, title)
            _, pause = wait_for(process, "Pause")
            dpi = ctypes.windll.user32.GetDpiForWindow(hwnd)
            label = "Remove from Favorites" if initial else "Add to Favorites"
            _, heart = wait_for(process, label, min_y=pause.y - round(30 * dpi / 96))
            time.sleep(3)
            start = len(samples(trace))
            for n in range(8):
                click_control(hwnd, heart)
                expected = initial if n % 2 else not initial
                deadline = time.monotonic() + 3
                while liked() != expected and time.monotonic() < deadline:
                    time.sleep(0.01)
                assert liked() == expected, f"Favorite toggle {n + 1} did not persist"
                time.sleep(0.25)
            time.sleep(2)
            observed = samples(trace)[start:]
            wait_for(process, "Pause")
            screenshot(hwnd, output / "playing.png")
        finally:
            close(process)
    counts = ("track_listings", "track_pages", "missing_title_cells", "cover_requests",
              "cover_loads", "browser_prepaints", "callbacks", "decode_errors", "device_errors")
    results = {key: sum(int(row[key]) for row in observed) for key in counts}
    results.update(dpi=dpi, desktop=desktop, toggles=8, samples=len(observed),
                   browser_render_max_us=max(int(row["browser_render_max_us"]) for row in observed))
    (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
    assert results["callbacks"] > 0 and not results["decode_errors"] and not results["device_errors"], results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            exercise(args.exe, args.test_exe, args.output)
        except BaseException:
            target = args.output if args.output.is_dir() else args.output.parent
            (target / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe),
             str(args.test_exe), str(args.output), "--worker"], 120)
