"""Exercise the native row inspector and durable preparation controls on a private desktop."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import sys
import time
import traceback

from capture_interface import hover, press
from capture_reference_workspaces import named_controls, resize
from private_desktop import run, verify_worker
from qualify_cue_latency import process_memory
from qualify_identities import until
from qualify_music_browser import browser_states, click, close, launch, panel, profile, tabs, wait_for
from qualify_spectrum import click_control, screenshot


def readonly(path):
    return sqlite3.connect(path.resolve(strict=True).as_uri() + "?mode=ro", uri=True)


def journey(args):
    verify_worker()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    library = out / "library.sqlite3"
    with readonly(args.catalog) as source, sqlite3.connect(library) as db:
        source.backup(db)
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Preparation session',0,0)").lastrowid
        for position, track in enumerate([*args.ids, args.ids[0]]):
            db.execute("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       (playlist, track, position))
        title, path = db.execute("SELECT t.title,f.path FROM tracks t JOIN files f ON f.id=t.source WHERE t.id=?",
                                 (args.ids[0],)).fetchone()
    config = profile(None, 1000)
    center = config["layout"]["center"]
    browser = center["children"][1]["children"][0]["info"]["panel"]["state"]
    browser["current"].update(location=dict(Playlist=playlist), query=title)
    cols = dict(columns=[dict(field=f, width=w) for f, w in [("Title", 230), ("Analysis", 184), ("Length", 70)]])
    browser["layouts"] = dict(version=3, mixed=cols, disc=cols, playlist=cols)
    center["children"] = [center["children"][1], tabs(panel("analysis", 5))]
    center["info"]["stack"]["sizes"] = [650, 330]
    (out / "analysis-settings.json").write_text(json.dumps({"visible_previews": "analyzed_only"}))
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(out / "trace.csv")
    analysis = out / "analysis.sqlite3"

    def rows(sql, *values):
        with readonly(analysis) as db:
            return db.execute(sql, values).fetchall()

    app = launch(args.exe, out, config)
    report = {}
    anchor = f"Inspect analysis for {title}"

    def close_inspector(hwnd):
        press(hwnd, 0x1B)
        until(lambda: all(r["name"] != "Manage analysis" for r in named_controls(hwnd)), message="inspector dismissal")

    def timed_action(label, role, condition):
        window, point = wait_for(app, label, role=role)
        start = time.perf_counter()
        click_control(window, point)
        while not condition():
            if time.perf_counter() - start > 10:
                raise RuntimeError(f"No durable response to {label}")
            time.sleep(.005)
        report.setdefault("control_ms", {})[label] = round(1000 * (time.perf_counter() - start), 1)

    try:
        hwnd, point = wait_for(app, anchor, timeout=60, role="Button")
        report["dpi"] = ctypes.windll.user32.GetDpiForWindow(hwnd)
        click(app, anchor, role="Button")
        wait_for(app, "Prepare Waveform preview", role="Button")
        screenshot(hwnd, out / "inspector.png")
        assert rows("SELECT count(*) FROM requests") == [(0,)]
        assert rows("SELECT count(*) FROM jobs") == [(0,)]
        if args.capture_progress:
            click(app, "Prepare Waveform overview", role="Button")
            close_inspector(hwnd)
            def progressing():
                return next((r for r in named_controls(hwnd) if r["kind"] == "DataItem" and r["name"].split("%")[0].isdigit()), None)
            wait_for(app, f"Open Request 1 · Waveform overview for {title}", role="Button")
            progress = until(progressing, timeout=60, message="determinate row progress")
            screenshot(hwnd, out / "progress.png")
            until(lambda: rows("SELECT count(*) FROM artifacts") == [(1,)], timeout=120, message="overview commit")
            wait_for(app, "Overview ready", role="DataItem")
            (out / "result.json").write_text(json.dumps(dict(dpi=report["dpi"], row=progress["name"]), indent=2))
            return
        close_inspector(hwnd)
        press(hwnd, 0x20)
        wait_for(app, "Prepare Waveform preview", role="Button")
        close_inspector(hwnd)
        wait_for(app, "Play", role="Button")
        click(app, "Pause analysis", role="Button")
        until(lambda: rows("SELECT paused FROM execution_policy") == [(1,)], message="global pause")
        click(app, "Panel menu", role="Button")
        wait_for(app, "Prepare 1 Filtered Track", role="MenuItem")
        hwnd, submenu = wait_for(app, "Prepare Entire Playlist", role="MenuItem")
        hover(hwnd, submenu.x, submenu.y)
        timed_action("Analyze All", "MenuItem", lambda: rows("SELECT count(*) FROM requests") == [(3,)])
        assert rows("SELECT count(*) FROM jobs") == [(0,)]
        click(app, anchor, role="Button")
        click(app, "Prepare Spectral summary", role="Button")
        until(lambda: rows("SELECT count(*) FROM requests") == [(4,)], message="overlapping track admission")
        click(app, "Open request 4 for Spectral summary", role="Button")
        click(app, "Pause for request 4", role="Button")
        until(lambda: rows("SELECT control FROM requests WHERE id=4") == [("paused",)], message="request pause")
        click(app, "Resume for request 4", role="Button")
        until(lambda: rows("SELECT control FROM requests WHERE id=4") == [("active",)], message="request resume")
        assert rows("SELECT paused FROM execution_policy") == [(1,)]
        timed_action("Cancel for request 4", "Button", lambda: rows("SELECT control FROM requests WHERE id=4") == [("canceled",)])
        click(app, "Retry for request 4", role="Button")
        until(lambda: rows("SELECT control FROM requests WHERE id=4") == [("active",)], message="retry")
        click(app, "Prepare next for request 4", role="Button")
        until(lambda: rows("SELECT next_request FROM execution_policy") == [(4,)], message="priority")
        click(app, "Show all preparation requests", role="Button")
        click(app, "Prepare in parallel", role="Button")
        until(lambda: rows("SELECT parallel FROM execution_policy") == [(1,)], message="parallel preparation")
        click(app, "Resume analysis", role="Button")
        until(lambda: rows("SELECT count(*) FROM members WHERE request=1") == [(len(set(args.ids)),)], timeout=90,
              message="whole playlist membership through an active filter")
        until(lambda: rows("SELECT count(*) FROM jobs WHERE state='running'")[0][0], message="active preparation")
        screenshot(hwnd, out / "active.png")
        timed_action("Pause analysis", "Button", lambda: rows("SELECT paused FROM execution_policy") == [(1,)]
                     and rows("SELECT count(*) FROM jobs WHERE state='running'") == [(0,)])
        click(app, "Resume analysis", role="Button")
        until(lambda: rows("SELECT count(*) FROM artifacts") == [(3*len(set(args.ids)),)], timeout=120,
              message="all three products and overlapping spectral summary")
        click(app, anchor, role="Button")
        wait_for(app, "3 products retained", role="DataItem")
        wait_for(app, "Manage analysis", role="Button")
        assert not any(c["name"].startswith("Prepare Waveform") for c in named_controls(hwnd))
        screenshot(hwnd, out / "retained.png")
        close_inspector(hwnd)
        attempts = rows("SELECT id,attempt FROM jobs ORDER BY id")
        click(app, "Panel menu", role="Button")
        hwnd, submenu = wait_for(app, "Prepare 1 Filtered Track", role="MenuItem")
        hover(hwnd, submenu.x, submenu.y)
        click(app, "Analyze All", role="MenuItem")
        until(lambda: rows("SELECT count(*) FROM requests WHERE id>4 AND sealed") == [(3,)], message="filtered batch")
        assert rows("SELECT DISTINCT recording FROM members WHERE request>4") == [(args.ids[0],)]
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == attempts
        report["filtered_batch_tracks"] = 1
        screenshot(hwnd, out / "requests.png")
        resize(hwnd, 920, 660)
        wait_for(app, "Pause analysis", role="Button")
        screenshot(hwnd, out / "compact.png")
        report["memory"] = process_memory(app)
        report["attempts"] = rows("SELECT id,attempt FROM jobs ORDER BY id")
    except Exception:
        if app.poll() is None:
            hwnd = wait_for(app)
            screenshot(hwnd, out / "failure.png")
            (out / "controls.json").write_text(json.dumps(named_controls(hwnd), indent=2))
        raise
    finally:
        close(app)
    app = launch(args.exe, out)
    try:
        hwnd, _ = wait_for(app, anchor, timeout=60)
        click(app, anchor, role="Button")
        wait_for(app, "3 products retained", role="DataItem")
        wait_for(app, "Manage analysis", role="Button")
        assert not any(c["name"].startswith("Prepare Waveform") for c in named_controls(hwnd))
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == [tuple(row) for row in report["attempts"]]
        screenshot(hwnd, out / "restart.png")
        click(app, "Open request 4 for Spectral summary", role="Button")
        click(app, f"Show {title} in Music Browser", role="Button")
        until(lambda: all(r["name"] != "Preparation session" for r in named_controls(hwnd) if r["kind"] == "TabItem"),
              message="reveal navigation in the active browser")
        wait_for(app, "Play", role="Button")
        report["revealed_track"] = args.ids[0]
    finally:
        close(app)
    visit = browser_states(out / "workspace-v1.json")[1]["current"]
    assert Path(visit["bookmark"]["selected"]["Track"][0]) == Path(path), visit
    # The reveal may land in a dedicated album list. Also open its physical
    # folder as a configurable Tracks table with both evidence columns visible.
    browser["current"] = dict(location={"Folder": str(Path(path).parent)}, mode="tracks", query=title)
    cols["columns"].append(dict(field="Waveform", width=132))
    # Break one typed metadata read in the disposable catalog, then restore it
    # without scrolling or reopening the folder.
    with sqlite3.connect(library) as db:
        source_id, digest = db.execute("SELECT f.id,f.verified_audio FROM files f JOIN tracks t ON f.id=t.source WHERE t.id=?",
                                       (args.ids[0],)).fetchone()
        db.execute("PRAGMA ignore_check_constraints=ON")
        db.execute("UPDATE files SET verified_audio=x'00' WHERE id=?", (source_id,))
    app = launch(args.exe, out, config)
    try:
        hwnd, _ = wait_for(app, "Catalog lookup unavailable", timeout=60, role="DataItem")
        assert not any(c["name"] == "Outside catalog" for c in named_controls(hwnd))
        with sqlite3.connect(library) as db:
            db.execute("UPDATE files SET verified_audio=? WHERE id=?", (digest, source_id))
        wait_for(app, anchor, timeout=15, role="Button")
        report["folder_lookup_recovered"] = True
        wait_for(app, "Waveform ready", role="DataItem")
        click(app, anchor, role="Button")
        wait_for(app, "Manage analysis", role="Button")
        assert not any(c["name"].startswith("Prepare Waveform") for c in named_controls(hwnd))
        wait_for(app, "3 products retained", role="DataItem")
        screenshot(hwnd, out / "folder.png")
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == [tuple(row) for row in report["attempts"]]
    finally:
        close(app)
    report["tracks"] = len(set(args.ids))
    (out / "result.json").write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("catalog", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("ids", nargs="+", type=int)
    parser.add_argument("--capture-progress", action="store_true", help="Capture live determinate progress on one long track")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args)
        except Exception:
            (args.output / "failure.log").write_text(traceback.format_exc())
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 360)
