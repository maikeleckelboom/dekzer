"""Measure playlist entry edits with a scrolled playlist and an independent sibling."""
import argparse
from contextlib import closing
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from capture_reference_workspaces import drag, named_controls
from private_desktop import run, verify_worker
from qualify_browser_marks import samples
from qualify_identities import until
from qualify_music_browser import browser_states, click, close, launch, profile, right_click, wait_for
from qualify_spectrum import W, screenshot


def entry_ids(db, playlist):
    return [row[0] for row in db.execute(
        "SELECT id FROM playlist_entries WHERE playlist_id=? ORDER BY position,id", (playlist,))]


def prepare(db, root):
    def recording(title):
        return db.execute("SELECT id FROM tracks WHERE title=? AND present ORDER BY id LIMIT 1", (title,)).fetchone()[0]

    def playlist(name, titles):
        identity = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES(?,0,0)", (name,)).lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(identity, recording(title), n) for n, title in enumerate(titles)])
        return identity

    edited = playlist("Occurrence checks",
                      ["Second Movement"] * 40 + ["Opening Notes", "Mirror Hall", "Coda"] + ["Second Movement"] * 105)
    sibling = playlist("Sibling checks", ["First Light", "Opening Signal"])
    authored = entry_ids(db, edited)
    settings = profile(root, 540)
    panes = settings["layout"]["center"]["children"]
    affected = panes[1]["children"][0]["info"]["panel"]["state"]["current"]
    affected.update(location={"Playlist": edited},
                    bookmark=dict(selected={"Key": authored[40]},
                                  viewport=dict(anchor={"Key": authored[38]}, scroll=1216.0)))
    unrelated = panes[2]["children"][0]["info"]["panel"]["state"]["current"]
    unrelated.update(location={"Playlist": sibling}, query="title:Opening")
    return settings, edited, sibling


def measure(exe, output, settings, db, edited, sibling):
    trace = output / "playlist-residency.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    before = entry_ids(db, edited)
    unrelated = entry_ids(db, sibling)
    process = launch(exe, output, settings)
    stats = {}
    try:
        hwnd, opening = wait_for(process, "Opening Notes")
        _, command = wait_for(process, "Opening Signal")
        wait_for(process, "Coda")
        until(lambda: trace.is_file() and len(samples(trace)) >= 3, message="settled initial row and artwork load")
        dpi = ctypes.windll.user32.GetDpiForWindow(hwnd)
        screenshot(hwnd, output / "before.png")

        def edit(name, action, saved):
            # Flush prior activity before starting a new sampling interval.
            count = len(samples(trace))
            until(lambda: len(samples(trace)) > count, message="next diagnostics interval")
            start = len(samples(trace))
            action()
            until(saved, message=f"committed {name}")
            until(lambda: sum(int(row["track_listings"]) for row in samples(trace)[start:]) >= 1,
                  message=f"published {name}")
            count = len(samples(trace))
            until(lambda: len(samples(trace)) > count, message=f"settled {name}")
            rows = samples(trace)[start:]
            stats[name] = {key: sum(int(row.get(key, 0)) for row in rows)
                           for key in ("track_listings", "track_pages", "track_page_rows", "missing_title_cells", "cover_loads")}
            _, kept = wait_for(process, "Opening Notes")
            assert kept.y == opening.y, (name, kept.y, opening.y)
            _, other = wait_for(process, "Opening Signal")
            assert (other.x, other.y) == (command.x, command.y), name
            assert entry_ids(db, sibling) == unrelated
            screenshot(hwnd, output / f"{name}.png")

        def append():
            right_click(hwnd, W.POINT(command.x, command.y))
            click(process, "Add to Playlist", role="MenuItem")
            click(process, "Occurrence checks", role="MenuItem")

        edit("append", append, lambda: entry_ids(db, edited)[:-1] == before)
        appended = entry_ids(db, edited)

        def reorder():
            _, moving = wait_for(process, "Coda")
            _, dest = wait_for(process, "Mirror Hall")
            path = [W.POINT(moving.x + 14, moving.y), W.POINT(dest.x + 14, dest.y), dest]
            drag(hwnd, moving, path)

        reordered = appended[:41] + [appended[42], appended[41]] + appended[43:]
        edit("reorder", reorder, lambda: entry_ids(db, edited) == reordered)

        def remove():
            _, victim = wait_for(process, "Mirror Hall")
            right_click(hwnd, W.POINT(victim.x, victim.y))
            click(process, "Remove from Playlist", role="MenuItem")

        removed = [key for key in reordered if key != before[41]]
        edit("remove", remove, lambda: entry_ids(db, edited) == removed)
        (output / "visible-controls.json").write_text(json.dumps(named_controls(hwnd), indent=2), encoding="utf-8")
    finally:
        close(process)
    panes = browser_states(output / "workspace-v1.json")
    target = panes[1]["current"]["bookmark"]
    assert target["viewport"]["anchor"] == {"Key": before[38]} and target["viewport"]["scroll"] > 0, target
    assert target.get("selected") == {"Key": before[40]}, target
    assert panes[4]["current"]["query"] == "title:Opening"
    return dict(edits=stats, viewport=target["viewport"], selected=target["selected"],
                dpi=dpi, authored_entries=len(before))


def physical_append(exe, output, db, root):
    with db:
        mirror, sheet = db.execute(
            """SELECT t.id,f.path FROM tracks t JOIN files f ON f.id=t.anchor
               WHERE t.title='Mirror Hall' AND t.present ORDER BY t.id LIMIT 1"""
        ).fetchone()
        opening, = db.execute("SELECT id FROM tracks WHERE title='Opening Notes' AND present").fetchone()
        short = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Adoption checks',0,0)").lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(short, opening, 0), (short, mirror, 1)])

    cue = Path(sheet).resolve(strict=True)
    assert output.resolve() in cue.parents and cue.suffix == ".cue"
    settings = profile(root, 540)
    panes = settings["layout"]["center"]["children"]
    affected = panes[1]["children"][0]["info"]["panel"]["state"]["current"]
    affected.update(location={"Playlist": short})
    other = panes[2]["children"][0]["info"]["panel"]["state"]["current"]
    other.update(location={"Folder": str(cue.parent)}, query="title:Mirror")

    trace = output / "physical-append.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    old = entry_ids(db, short)
    process = launch(exe, output, settings)
    original = cue.read_bytes()
    try:
        hwnd, row = wait_for(process, "Opening Notes")
        _, fresh = wait_for(process, "Mirror Hall", min_x=row.x + 180)
        until(lambda: trace.is_file() and len(samples(trace)) >= 3, message="resident short playlist")
        cue.write_bytes(original.replace(b'TITLE "Mirror Hall"', b'TITLE "Mirror Hall Revised"'))
        assert cue.read_bytes() != original
        click(process, "Panel menu", min_x=fresh.x)
        click(process, "Refresh", role="MenuItem")
        _, fresh = wait_for(process, "Mirror Hall Revised", min_x=row.x + 180)
        _, old_row = wait_for(process, "Mirror Hall")
        assert old_row.x < fresh.x, (old_row.x, fresh.x)

        # The source pane adopts the edited CUE. The first occurrence is already
        # cached in the destination and the duplicate becomes immediately visible.
        count = len(samples(trace))
        until(lambda: len(samples(trace)) > count, message="settled physical folder refresh")
        start = len(samples(trace))
        right_click(hwnd, W.POINT(fresh.x, fresh.y))
        click(process, "Add to Playlist", role="MenuItem")
        click(process, "Adoption checks", role="MenuItem")
        until(lambda: entry_ids(db, short)[:-1] == old, message="committed physical append")
        until(lambda: sum(int(row["track_listings"]) for row in samples(trace)[start:]) >= 1,
              message="published the physical append")
        count = len(samples(trace))
        until(lambda: len(samples(trace)) > count, message="settled physical append")
        controls = named_controls(hwnd)
        boundary = (row.x + fresh.x) // 2
        matches = {c["y"] for c in controls if c["name"] == "Mirror Hall Revised" and c["x"] < boundary}
        assert len(matches) == 2, controls
        assert db.execute("SELECT title FROM tracks WHERE id=?", (mirror,)).fetchone() == ("Mirror Hall Revised",)
        assert not any(c["name"] == "Mirror Hall" for c in controls)
        screenshot(hwnd, output / "physical-append.png")
        return {key: sum(int(row.get(key, 0)) for row in samples(trace)[start:])
                for key in ("track_listings", "track_pages", "track_page_rows", "missing_title_cells", "cover_loads")}
    finally:
        close(process)
        cue.write_bytes(original)


def journey(exe, test_exe, output, baseline):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run([test_exe, "--exact", "--ignored", "browse::browser::tree::tests::seed_music_presentation"],
                   env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(output)), check=True)
    root = int((output / "presentation-root.txt").read_text())
    with closing(sqlite3.connect(output / "dekzer-library.sqlite3")) as db:
        with db:
            settings, edited, sibling = prepare(db, root)
        result = measure(exe, output, settings, db, edited, sibling)
        result["physical_append"] = physical_append(exe, output, db, root)
    result["desktop"] = desktop
    (output / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    for edit, counts in result["edits"].items():
        assert counts["track_listings"] == 1, (edit, counts)
        if not baseline:
            assert counts["missing_title_cells"] == 0 and counts["cover_loads"] == 0, (edit, counts)
            assert counts["track_pages"] <= (edit != "reorder"), (edit, counts)
            assert counts["track_page_rows"] <= (edit != "reorder"), (edit, counts)
    physical = result["physical_append"]
    assert physical["track_listings"] == 1, physical
    if not baseline:
        assert physical["missing_title_cells"] == 0 and physical["cover_loads"] == 0, physical
        assert physical["track_pages"] == 1, physical


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output, args.baseline)
        except BaseException:
            log = args.output if args.output.is_dir() else args.output.parent
            (log / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 150)
