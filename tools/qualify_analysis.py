"""Exercise the native row inspector, analysis commands and Activity panel on a private desktop."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import sys
import time
import traceback

from capture_interface import control_rects, press
from capture_reference_workspaces import named_controls, resize
from private_desktop import run, verify_worker
from qualify_cue_latency import process_memory
from qualify_identities import until
from qualify_music_browser import click, close, launch, panel, profile, tabs, wait_for
from qualify_spectrum import click_control, screenshot


def readonly(path):
    return sqlite3.connect(path.resolve(strict=True).as_uri() + "?mode=ro", uri=True)


def journey(args):
    verify_worker()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    library = out / "dekzer-library.sqlite3"
    with readonly(args.catalog) as source, sqlite3.connect(library) as db:
        source.backup(db)
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Preparation session',0,0)").lastrowid
        for position, track in enumerate([*args.ids, args.ids[0]]):
            db.execute("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       (playlist, track, position))
        title, path = db.execute("SELECT t.title,f.path FROM tracks t JOIN files f ON f.id=t.source WHERE t.id=?",
                                 (args.ids[0],)).fetchone()
        missing = None
        if args.missing is not None:
            # One playlist entry whose source is gone: it must surface as an
            # actionable problem without blocking the rest of the playlist.
            db.execute("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       (playlist, args.missing, len(args.ids) + 1))
            missing = db.execute("SELECT title FROM tracks WHERE id=?", (args.missing,)).fetchone()[0]
            db.execute("UPDATE files SET present=0 WHERE id=(SELECT source FROM tracks WHERE id=?)", (args.missing,))
    config = profile(None, 1000)
    center = config["layout"]["center"]
    browser = center["children"][1]["children"][0]["info"]["panel"]["state"]
    browser["current"].update(location=dict(Playlist=playlist), query=title)
    cols = dict(columns=[dict(field=f, width=w) for f, w in [("Title", 230), ("Analysis", 172), ("Length", 70)]])
    browser["layouts"] = dict(mixed=cols, disc=cols, playlist=cols)
    center["children"] = [center["children"][1], tabs(panel("analysis", 5))]
    center["info"]["stack"]["sizes"] = [650, 330]
    settings = {}
    if args.disk_pressure:
        settings["limits"] = {"free_space_reserve_bytes": 2**64 - 1}
    if args.storage_pressure:
        settings["limits"] = {"storage_bytes": 2, "cache_bytes": 0}
    (out / "analysis-settings.json").write_text(json.dumps(settings))
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(out / "trace.csv")
    analysis = out / "dekzer-analysis.sqlite3"
    distinct = len(set(args.ids))

    def rows(sql, *values):
        with readonly(analysis) as db:
            return db.execute(sql, values).fetchall()

    def all_tracks_ready():
        # Two Tracks can legitimately share one verified source and frame range.
        # Check each member's requested products through its actual job binding.
        completed = rows("SELECT m.track FROM members m JOIN requests r ON r.id=m.request "
                         "JOIN artifacts a ON a.job=m.job AND a.product=r.product "
                         "GROUP BY m.track HAVING count(DISTINCT a.product)=3")
        return {track for (track,) in completed} == set(args.ids)

    app = launch(args.exe, out, config)
    report = {}
    anchor = f"Analysis for {title}"

    def close_inspector(hwnd):
        press(hwnd, 0x1B)
        until(lambda: all(r["name"] != f"Analysis for {title}" or r["kind"] != "Group" for r in named_controls(hwnd)),
              message="inspector dismissal")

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
        wait_for(app, "Analyze Library", role="Button")
        click(app, anchor, role="Button")
        wait_for(app, f"Analyze {title}", role="Button")
        wait_for(app, "Waveform preview · Not analyzed")
        screenshot(hwnd, out / "inspector.png")
        assert rows("SELECT count(*) FROM requests") == [(0,)]
        assert rows("SELECT count(*) FROM jobs") == [(0,)]
        if args.disk_pressure:
            close_inspector(hwnd)
            click(app, "Panel menu", role="Button")
            click(app, "Analyze Playlist", role="MenuItem")
            wait_for(app, "Drive full", timeout=90)
            screenshot(hwnd, out / "drive-wait.png")
            attempts = rows("SELECT attempt FROM jobs")
            assert attempts and all(n == 0 for (n,) in attempts)
            close(app)
            settings["limits"].pop("free_space_reserve_bytes")
            (out / "analysis-settings.json").write_text(json.dumps(settings))
            app = launch(args.exe, out)
            until(all_tracks_ready, timeout=120, message="recovery after restoring filesystem headroom")
            report.update(held_attempts=attempts, artifacts=rows("SELECT count(*) FROM artifacts")[0][0],
                          simulated_reserve=True)
            (out / "result.json").write_text(json.dumps(report, indent=2))
            return
        if args.storage_pressure:
            close_inspector(hwnd)
            click(app, "Panel menu", role="Button")
            click(app, "Analyze Playlist", role="MenuItem")
            wait_for(app, "Raise the storage limit and retry", role="Button", timeout=90)
            screenshot(hwnd, out / "storage-wait.png")
            assert rows("SELECT count(*) FROM storage_denials")[0][0] > 0
            attempts = rows("SELECT id,attempt FROM jobs ORDER BY id")
            assert any(attempt == 0 for _, attempt in attempts)
            close(app)
            app = launch(args.exe, out)
            wait_for(app, "Raise the storage limit and retry", role="Button")
            assert rows("SELECT id,attempt FROM jobs ORDER BY id") == attempts
            click(app, "Raise the storage limit and retry", role="Button")
            click(app, "5 GB", role="MenuItem")
            until(all_tracks_ready, timeout=120, message="storage recovery without source reconciliation")
            assert rows("SELECT count(*) FROM storage_denials") == [(0,)]
            assert rows("SELECT count(*) FROM request_retries") == [(0,)]
            assert json.loads((out / "analysis-settings.json").read_text())["limits"]["storage_bytes"] == 5 << 30
            if missing:
                wait_for(app, "Show problems in Preparation session", role="Button")
            click(app, "Analysis options", role="Button")
            click(app, "No limit", role="MenuItem")
            until(lambda: "storage_bytes" not in json.loads((out / "analysis-settings.json").read_text())["limits"],
                  message="remove the optional storage limit")
            close(app)
            app = launch(args.exe, out)
            wait_for(app, "Analysis options", role="Button")
            assert all_tracks_ready()
            report.update(held_attempts=attempts, artifacts=rows("SELECT count(*) FROM artifacts")[0][0],
                          raised_budget_gib=5, final_limit=None)
            (out / "result.json").write_text(json.dumps(report, indent=2))
            return
        if args.capture_progress:
            click(app, f"Analyze {title} next", role="Button")
            close_inspector(hwnd)

            def progressing():
                # The row's Analysis cell, not the panel's workload phase.
                return next((r for r in named_controls(hwnd) if r["kind"] == "DataItem"
                             and r["name"].startswith("Analyzing ") and r["name"][-1] == "%"), None)
            progress = until(progressing, timeout=60, message="determinate row progress")
            screenshot(hwnd, out / "progress.png")
            until(lambda: rows("SELECT count(*) FROM artifacts") == [(3,)], timeout=180, message="track analysis")
            (out / "result.json").write_text(json.dumps(dict(dpi=report["dpi"], row=progress["name"]), indent=2))
            return
        close_inspector(hwnd)
        # Space reaches the focused cell even though it also toggles playback.
        press(hwnd, 0x20)
        wait_for(app, f"Analyze {title}", role="Button")
        close_inspector(hwnd)
        wait_for(app, "Play", role="Button")
        click(app, "Pause All Analysis", role="Button")
        until(lambda: rows("SELECT paused FROM execution_policy") == [(1,)], message="global pause")
        click(app, "Panel menu", role="Button")
        wait_for(app, "Analyze 1 Filtered Track", role="MenuItem")
        timed_action("Analyze Playlist", "MenuItem", lambda: rows("SELECT count(*) FROM requests") == [(3,)])
        assert rows("SELECT count(*) FROM jobs") == [(0,)]
        # Asking again while the playlist is unfinished names the same work.
        click(app, "Panel menu", role="Button")
        click(app, "Analyze Playlist", role="MenuItem")
        time.sleep(1)
        assert rows("SELECT count(*) FROM requests") == [(3,)]
        wait_for(app, "Show Preparation session", role="Button")
        wait_for(app, "Resume All Analysis", role="Button")
        assert not any(c["name"] in ("Pause Preparation session", "Resume Preparation session")
                       for c in named_controls(hwnd))
        # Move one track of the queued playlist ahead without stopping it.
        click(app, anchor, role="Button")
        click(app, f"Analyze {title} next", role="Button")
        until(lambda: rows("SELECT count(*) FROM requests") == [(6,)], message="track priority admission")
        until(lambda: rows("SELECT next_request FROM execution_policy") == [(4,)], message="priority")
        close_inspector(hwnd)
        wait_for(app, f"Pause {title}", role="Button")
        click(app, f"Pause {title}", role="Button")
        until(lambda: rows("SELECT control FROM requests WHERE id=4") == [("paused",)], message="workload pause")
        click(app, f"Resume {title}", role="Button")
        until(lambda: rows("SELECT control FROM requests WHERE id=4") == [("active",)], message="workload resume")
        assert rows("SELECT paused FROM execution_policy") == [(1,)]
        click(app, "Pause Preparation session", role="Button")
        wait_for(app, "Resume Preparation session", role="Button")
        timed_action(f"Stop analyzing {title}", "Button",
                     lambda: rows("SELECT control FROM requests WHERE id=4") == [("canceled",)])
        # A hold on the surviving workload outlives both its neighbor and a global resume.
        control_rects(hwnd, ["Resume All Analysis"], focus=True)
        press(hwnd, 0x0D)
        wait_for(app, "1 paused")
        wait_for(app, "Resume Preparation session", role="Button")
        screenshot(hwnd, out / "single-held.png")
        assert rows("SELECT control FROM requests WHERE id=1") == [("paused",)]
        click(app, "Pause All Analysis", role="Button")
        wait_for(app, "Resume All Analysis", role="Button")
        control_rects(hwnd, ["Resume Preparation session"], focus=True)
        press(hwnd, 0x20)
        until(lambda: rows("SELECT control FROM requests WHERE id=1") == [("active",)],
              message="resuming the last independently paused workload")
        until(lambda: all(c["name"] not in ("Pause Preparation session", "Resume Preparation session")
                          for c in named_controls(hwnd)), message="single global pause control")
        wait_for(app, "Play", role="Button")
        screenshot(hwnd, out / "single-global.png")
        assert rows("SELECT paused FROM execution_policy") == [(1,)]
        click(app, anchor, role="Button")
        click(app, f"Analyze {title} next", role="Button")
        until(lambda: rows("SELECT next_request FROM execution_policy") == [(7,)], message="renewed priority")
        close_inspector(hwnd)
        click(app, "Analysis options", role="Button")
        click(app, "Use More Processor Cores", role="MenuItem")
        until(lambda: rows("SELECT parallel FROM execution_policy") == [(1,)], message="parallel preparation")
        click(app, "Resume All Analysis", role="Button")
        playlist_tracks = distinct + (1 if missing else 0)
        until(lambda: rows("SELECT count(*) FROM members WHERE request=1") == [(playlist_tracks,)], timeout=90,
              message="whole playlist membership through an active filter")
        until(lambda: rows("SELECT count(*) FROM jobs WHERE state='running'")[0][0], message="active preparation")
        screenshot(hwnd, out / "active.png")
        timed_action("Pause All Analysis", "Button", lambda: rows("SELECT paused FROM execution_policy") == [(1,)]
                     and rows("SELECT count(*) FROM jobs WHERE state='running'") == [(0,)])
        click(app, "Resume All Analysis", role="Button")
        until(all_tracks_ready, timeout=180, message="all three products for every available track")
        click(app, anchor, role="Button")
        wait_for(app, "Waveform overview · Ready")
        assert not any(c["name"].startswith(f"Analyze {title}") for c in named_controls(hwnd))
        screenshot(hwnd, out / "retained.png")
        close_inspector(hwnd)
        if missing:
            # Finished work leaves the panel; the unavailable track remains actionable.
            hwnd, _ = wait_for(app, "Show problems in Preparation session", timeout=30, role="Button")
            assert not any(c["name"] == "Show Preparation session" for c in named_controls(hwnd))
            screenshot(hwnd, out / "attention.png")
            click(app, "Show problems in Preparation session", role="Button")
            wait_for(app, f"Show {missing} in the Music Browser", role="Button")
            screenshot(hwnd, out / "problems.png")
            click(app, "Show all analysis", role="Button")
        attempts = rows("SELECT id,attempt FROM jobs ORDER BY id")
        click(app, "Panel menu", role="Button")
        click(app, "Analyze 1 Filtered Track", role="MenuItem")
        until(lambda: rows("SELECT count(*) FROM requests WHERE id>9 AND sealed") == [(3,)], message="filtered batch")
        assert rows("SELECT DISTINCT track FROM members WHERE request>9") == [(args.ids[0],)]
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == attempts
        assert rows("SELECT tracks FROM request_reuse WHERE request=10") == [(1,)]
        report["filtered_batch_reused_tracks"] = 1
        click(app, "Panel menu", role="Button")
        click(app, "Choose Product for Playlist", role="MenuItem")
        click(app, "Spectral summary", role="MenuItem")
        until(lambda: rows("SELECT product,sealed FROM requests WHERE id>12") == [(4, 1)],
              timeout=60, message="one independent playlist product")
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == attempts
        report["single_product"] = "Spectral summary"
        screenshot(hwnd, out / "panel.png")
        resize(hwnd, 920, 660)
        wait_for(app, "Analyze Library", role="Button")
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
        wait_for(app, "Spectral summary · Ready")
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == [tuple(row) for row in report["attempts"]]
        screenshot(hwnd, out / "restart.png")
        close_inspector(hwnd)
        if missing:
            click(app, "Show problems in Preparation session", timeout=30, role="Button")
            # The catalog marks this file missing, so the browser declines to
            # reveal it with a notification and keeps its location.
            click(app, f"Show {missing} in the Music Browser", role="Button")
            time.sleep(1)
            assert any(r["name"] == "Preparation session" for r in named_controls(hwnd) if r["kind"] == "TabItem")
            wait_for(app, f"Show {missing} in the Music Browser", role="Button")
            report["reveal_of_missing_track"] = "declined; location kept"
            click(app, "Show all analysis", role="Button")
            timed_action("Dismiss problems in Preparation session", "Button",
                         lambda: rows("SELECT control FROM requests WHERE id=1") == [("canceled",)])
            until(lambda: all(r["name"] != "Show problems in Preparation session" for r in named_controls(hwnd)),
                  message="dismissed problems leave the panel")
            assert all_tracks_ready()
    finally:
        close(app)
    # Open the first track's physical folder as a configurable Tracks table
    # with both evidence columns visible.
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
        hwnd, _ = wait_for(app, "Status unavailable", timeout=60, role="DataItem")
        assert not any(c["name"] == "Not in Library" for c in named_controls(hwnd))
        with sqlite3.connect(library) as db:
            db.execute("UPDATE files SET verified_audio=? WHERE id=?", (digest, source_id))
        wait_for(app, anchor, timeout=15, role="Button")
        report["folder_lookup_recovered"] = True
        wait_for(app, "Waveform ready", role="DataItem")
        click(app, anchor, role="Button")
        wait_for(app, "Waveform preview · Ready")
        assert not any(c["name"].startswith(f"Analyze {title}") for c in named_controls(hwnd))
        screenshot(hwnd, out / "folder.png")
        assert rows("SELECT id,attempt FROM jobs ORDER BY id") == [tuple(row) for row in report["attempts"]]
    finally:
        close(app)
    report["tracks"] = distinct
    (out / "result.json").write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("catalog", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("ids", nargs="+", type=int)
    parser.add_argument("--missing", type=int, help="A further track whose source the journey marks unavailable")
    parser.add_argument("--disk-pressure", action="store_true", help="Hold an isolated workload with a simulated volume reserve")
    parser.add_argument("--storage-pressure", action="store_true", help="Exercise capacity admission and recovery across restart")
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
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 420)
