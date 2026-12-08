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

from capture_interface import modified_key
from private_desktop import run, verify_worker
from qualify_music_browser import browser_states, close, launch, profile, wait_for
from qualify_spectrum import click_control, screenshot


def samples(trace):
    with trace.open(newline="") as stream:
        return list(csv.DictReader(stream))


def after_startup_scan(trace):
    # This one-root fixture publishes a full mark read on startup and again
    # after its Discover scan. Wait for that publication and its table pages
    # before attributing listing work to a heart click.
    deadline = time.monotonic() + 40
    while time.monotonic() < deadline:
        observed = samples(trace) if trace.exists() else []
        if (sum(int(row["full_mark_reads"]) for row in observed) >= 2
                and all(int(observed[-1][key]) == 0 for key in ("full_mark_reads", "track_listings", "track_pages"))):
            return len(observed)
        time.sleep(0.1)
    raise AssertionError("Startup collection scan and visible pages did not settle")


def rating_membership(exe, output, database, root, track):
    # The fixture player has closed. Build a sibling with two independently
    # addressable occurrences of the same recording and a rating filter.
    with sqlite3.connect(database) as db:
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Rated repeats',0,0)").lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(playlist, track, 0), (playlist, track, 1)])
        db.execute("DELETE FROM ratings WHERE track_id=?", (track,))
    settings = profile(root, 540, query="title:Opening")
    current = settings["layout"]["center"]["children"][2]["children"][0]["info"]["panel"]["state"]["current"]
    current.update(location={"Playlist": playlist}, query="rating:5")
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(output / "rating-playback.csv")
    process = launch(exe, output, settings)
    try:
        hwnd, title = wait_for(process, "Opening Notes")
        _, empty = wait_for(process, "No matching tracks")
        click_control(hwnd, title)
        click_control(hwnd, title)
        wait_for(process, "Pause")
        click_control(hwnd, title)
        modified_key(hwnd, 0x12, ord("5"))
        # The primary always contains Opening Notes. Require the occurrence
        # on the independently docked, filtered side.
        wait_for(process, "Opening Notes · Now playing", min_x=(title.x + empty.x) // 2)
        screenshot(hwnd, output / "rated-repeats.png")
        modified_key(hwnd, 0x12, ord("3"))
        wait_for(process, "No matching tracks")
        modified_key(hwnd, 0x11, ord("Z"))
        wait_for(process, "Opening Notes · Now playing", min_x=(title.x + empty.x) // 2)
        modified_key(hwnd, 0x11, ord("Y"))
        wait_for(process, "No matching tracks")
        wait_for(process, "Pause")
    finally:
        close(process)
    with sqlite3.connect(f"{database.as_uri()}?mode=ro", uri=True) as db:
        assert db.execute("SELECT stars FROM ratings WHERE track_id=?", (track,)).fetchone() == (3,)
        assert db.execute("SELECT count(*) FROM playlist_entries WHERE playlist_id=?", (playlist,)).fetchone() == (2,)
    panels = browser_states(output / "workspace-v1.json")
    assert panels[1]["current"]["query"] == "title:Opening" and panels[4]["current"]["query"] == "rating:5"


def rapid_physical_marks(exe, output, database, root, track):
    settings = profile(root, 1000)
    with sqlite3.connect(database) as db:
        source, = db.execute("SELECT f.path FROM tracks t JOIN files f ON f.id=t.source WHERE t.id=?", (track,)).fetchone()
        initially_liked = bool(db.execute("SELECT 1 FROM likes WHERE track_id=?", (track,)).fetchone())
    current = settings["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]["current"]
    current.update(location={"Folder": str(Path(source).parent)}, query="title:Opening")
    trace = output / "physical-marks.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, output, settings)
    try:
        hwnd, title = wait_for(process, "Opening Notes")
        click_control(hwnd, title)
        click_control(hwnd, title)
        _, pause = wait_for(process, "Pause")
        label = "Remove from Favorites" if initially_liked else "Add to Favorites"
        bottom = pause.y - round(30 * ctypes.windll.user32.GetDpiForWindow(hwnd) / 96)
        _, heart = wait_for(process, label, min_y=bottom)
        start = after_startup_scan(trace)
        # Queue several intents before the first transaction can acknowledge.
        with sqlite3.connect(database) as writer:
            writer.execute("BEGIN IMMEDIATE")
            for _ in range(5):
                click_control(hwnd, heart)
            click_control(hwnd, title)
            for rating in ("2", "5", "1"):
                modified_key(hwnd, 0x12, ord(rating))
        final = "Add to Favorites" if initially_liked else "Remove from Favorites"
        wait_for(process, final, min_y=bottom)
        until = time.monotonic() + 5
        with sqlite3.connect(database) as db:
            while time.monotonic() < until:
                if db.execute("SELECT stars FROM ratings WHERE track_id=?", (track,)).fetchone() == (1,):
                    break
                time.sleep(0.05)
            assert db.execute("SELECT stars FROM ratings WHERE track_id=?", (track,)).fetchone() == (1,)
            assert bool(db.execute("SELECT 1 FROM likes WHERE track_id=?", (track,)).fetchone()) != initially_liked
        time.sleep(2)
        totals = {key: sum(int(row[key]) for row in samples(trace)[start:])
                  for key in ("full_mark_reads", "track_listings", "decode_errors", "device_errors")}
        assert not any(totals.values()), totals
        return totals
    finally:
        close(process)


def exercise(exe, test_exe, output, baseline):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run([test_exe, "--exact", "--ignored", "browse::browser::tree::tests::seed_music_presentation"],
                   env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(output)), check=True)
    root = int((output / "presentation-root.txt").read_text())
    database = output / "dekzer-library.sqlite3"
    trace = output / "playback.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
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
            start = after_startup_scan(trace)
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
    if not baseline:
        assert all(results[key] == 0 for key in ("track_listings", "track_pages", "missing_title_cells")), results
        rating_membership(exe, output, database, root, track)
        results["keyboard_rating_membership"] = True
        results["rapid_physical_marks"] = rapid_physical_marks(exe, output, database, root, track)
        (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--baseline", action="store_true", help="Record the prior behavior for comparison")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            exercise(args.exe, args.test_exe, args.output, args.baseline)
        except BaseException:
            target = args.output if args.output.is_dir() else args.output.parent
            (target / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe),
             str(args.test_exe), str(args.output), *(["--baseline"] if args.baseline else []), "--worker"], 120)
