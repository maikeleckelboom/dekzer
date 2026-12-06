"""Verify whole-program and whole-playlist commands on an isolated Windows desktop."""
import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import traceback

from capture_interface import control_rects, modified_key, press
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import click, close, launch, profile, wait_for
from qualify_spectrum import click_control, screenshot, user32


def contents(db, name):
    return [r[0] for r in db.execute(
        """SELECT e.track_id FROM playlist_entries e JOIN playlists p ON p.id=e.playlist_id
           WHERE p.name=? ORDER BY e.position,e.id""", (name,))]


def view(root, location, query="", width=1000):
    settings = profile(root, width)
    current = settings["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]["current"]
    current.update(location=location, query=query, sort=["Title", True])
    return settings


def journey(exe, test_exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run([test_exe, "--exact", "--ignored", "browser::tree::tests::seed_music_browser_qualification"],
                   env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(output)), check=True)
    root = int((output / "reference-root.txt").read_text())
    database = output / "library.sqlite3"
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        members = db.execute("SELECT album_id,number FROM release_discs WHERE title='Live Set' ORDER BY number").fetchall()
        assert len(members) == 2, members
        programs = [[r[0] for r in db.execute(
            "SELECT id FROM tracks WHERE album_id=? AND present ORDER BY part", (album,))] for album, _ in members]
        full = programs[0] + programs[1]
        assert len(programs[0]) > 1 and len(programs[1]) > 1
        release = {"Release": dict(root=root, id=members[0][0], title="Live Set")}
        disc = {"Album": dict(root=root, id=members[1][0], title="Live Set (CD2)")}
        process = launch(exe, output, view(root, release, "title:Chapter 01"))
        try:
            hwnd, _ = wait_for(process, "Add to Playlist")
            action_top = control_rects(hwnd, ["Add to Playlist"])[0][1]
            screenshot(hwnd, output / "release-filtered.png")
            control_rects(hwnd, ["Play"], min_y=action_top, focus=True)
            press(hwnd, 0x20)
            wait_for(process, "Pause")
            control_rects(hwnd, ["Add to Playlist"], focus=True)
            press(hwnd, 0x0D)
            click(process, "New Playlist…")
            wait_for(process, "Playlist name")
            press(hwnd, 0x23)  # End collapses the selected default name.
            user32.SendMessageW(hwnd, 0x0102, ord("Q"), 1)
            modified_key(hwnd, 0x11, ord("Z"))
            press(hwnd, 0x0D)
            until(lambda: contents(db, "Live Set") == full, message="the whole release in authored order")
        finally:
            close(process)

        process = launch(exe, output, view(root, disc, "title:Chapter 01", width=390))
        try:
            hwnd, _ = wait_for(process, "Play CD")
            screenshot(hwnd, output / "cd-filtered.png")
            click(process, "Add to Playlist")
            click(process, "New Playlist…")
            wait_for(process, "Playlist name")
            press(hwnd, 0x1B)
            disc_name, = db.execute("SELECT name FROM playlists WHERE name LIKE 'Live Set%CD 2%'").fetchone()
            until(lambda: contents(db, disc_name) == programs[1], message="the whole CD in authored order")
            click(process, "Add to Playlist")
            click(process, "Live Set", role="MenuItem")
            until(lambda: contents(db, "Live Set") == full + programs[1], message="CD appended with repeats")
        finally:
            close(process)

        source, = db.execute("SELECT id FROM playlists WHERE name='Live Set'").fetchone()
        original = contents(db, "Evening Session")
        process = launch(exe, output, view(root, {"Playlist": source}, "title:Chapter 01"))
        try:
            hwnd, panel = wait_for(process, "Panel menu")
            click_control(hwnd, panel)
            click(process, "Add to Another Playlist")
            click(process, "Evening Session", role="MenuItem")
            until(lambda: contents(db, "Evening Session") == original + full + programs[1],
                  message="every playlist occurrence in authored order")
            def occurrences():
                return db.execute("SELECT e.id,e.track_id,e.position,e.added_at FROM playlist_entries e "
                                  "JOIN playlists p ON p.id=e.playlist_id WHERE p.name='Evening Session' "
                                  "ORDER BY e.position,e.id").fetchall()
            saved = occurrences()
            click(process, "Dekzer menu")
            click(process, "Undo Add to Playlist")
            until(lambda: contents(db, "Evening Session") == original, message="undo the complete append")
            click(process, "Dekzer menu")
            click(process, "Redo Add to Playlist")
            until(lambda: occurrences() == saved, message="restore every playlist occurrence with its ID")
            # A second writer changes the first appended occurrence. Undo will
            # reach it after attempting to remove later rows in this transaction.
            entry, _, _, added_at = saved[len(original)]
            with closing(sqlite3.connect(database)) as peer:
                peer.execute("UPDATE playlist_entries SET added_at=? WHERE id=?", (added_at + 1, entry))
                peer.commit()
                concurrent = occurrences()
                click(process, "Dekzer menu")
                click(process, "Undo Add to Playlist")
                wait_for(process, "This item has changed since the edit.")
                assert occurrences() == concurrent
                click(process, "Dekzer menu")
                wait_for(process, "Skip Failed Undo")
                press(hwnd, 0x1B)
                peer.execute("UPDATE playlist_entries SET added_at=? WHERE id=?", (added_at, entry))
                peer.commit()
            click(process, "Dekzer menu")
            click(process, "Undo Add to Playlist")
            until(lambda: contents(db, "Evening Session") == original, message="retry after conflict")
            click(process, "Dekzer menu")
            click(process, "Redo Add to Playlist")
            until(lambda: occurrences() == saved, message="redo after conflict")
            assert contents(db, "Live Set") == full + programs[1]
        finally:
            close(process)
    (output / "result.json").write_text(json.dumps(dict(desktop=desktop, release_tracks=len(full),
        cd_tracks=len(programs[1]), combined_entries=len(original + full + programs[1]),
        filtered=True, sorted=True, original_preserved=True, local_text_undo=True, bulk_redo_preserved_ids=True, concurrent_change_rolled_back=True), indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output)
        except BaseException:
            log = args.output if args.output.is_dir() else args.output.parent
            (log / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 150)
