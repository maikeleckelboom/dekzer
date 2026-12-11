"""Measure registration, catalog commits, native rows and rendered PCM on a private desktop.

The source is read-only. Each invocation creates a new isolated profile. Its
screenshot, databases and traces are private; report.json contains only metrics.
The release-bearing fixture must outlast the playback action for the loaded run.
"""
import argparse
import csv
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from threading import Event

from capture_interface import modified_key, press
from capture_reference_workspaces import resize
from private_desktop import run, verify_worker
from qualify_cue_latency import process_cpu, process_memory
from qualify_music_browser import click, close, launch, panel, tabs, wait_for
from qualify_spectrum import click_control, screenshot
from qualify_waveform import counter_frequency, performance_counter
from workspace_layout import LAYOUT_VERSION


def workspace(root):
    def stack(axis, sizes, *children):
        return dict(panel_name="StackPanel", children=list(children),
                    info=dict(stack=dict(axis=axis, sizes=sizes)))

    def browser(identity, location):
        return tabs(panel("browser", identity, current=dict(location=location, mode="tracks", query="")))

    left = stack(1, [300, 380], browser(1, {"Folder": str(root)}), tabs(panel("analysis", 3)))
    center = stack(0, [500, 780], left, browser(2, {"Library": None}))
    return dict(volume=0.8, layout=dict(version=LAYOUT_VERSION, center=center),
                workspace=dict(active=1), window=dict(close_to_tray=False))


def readonly(path):
    return sqlite3.connect(path.resolve(strict=True).as_uri() + "?mode=ro", uri=True)


def io_bytes(app):
    counters = (ctypes.c_ulonglong * 6)()
    if not ctypes.windll.kernel32.GetProcessIoCounters(ctypes.c_void_p(int(app._handle)), ctypes.byref(counters)):
        raise ctypes.WinError()
    return {"readBytes": counters[3], "writeBytes": counters[4]}


def catalog_left(hwnd):
    bounds = wintypes.RECT()
    if not ctypes.windll.user32.GetWindowRect(hwnd, ctypes.byref(bounds)):
        raise ctypes.WinError()
    return bounds.left + round((bounds.right - bounds.left) * .385)


def filter_rows(app, hwnd, text):
    click(app, "Filter this view", role="Edit", min_x=catalog_left(hwnd))
    modified_key(hwnd, 0x11, ord("A"))
    if text:
        for char in text:
            ctypes.windll.user32.SendMessageW(hwnd, 0x0102, ord(char), 1)
    else:
        press(hwnd, 0x08)


def open_filter(app, hwnd):
    try:
        wait_for(app, "Filter this view", role="Edit", min_x=catalog_left(hwnd), timeout=.5)
    except RuntimeError:
        click(app, "Filter this view", role="Button", min_x=catalog_left(hwnd))


def track_filter(title, album):
    return " ".join(f"{field}:{word}" for field, text in (("title", title), ("album", album))
                    for word in text.split())


def observe_catalog(profile, start, stop, first, metrics):
    frequency = counter_frequency()
    sql = """SELECT (SELECT count(*) FROM roots),
                    (SELECT count(*) FROM tracks WHERE present),
                    (SELECT count(*) FROM discs WHERE is_release),
                    (SELECT count(*) FROM catalog_owners),
                    (SELECT count(*) FROM files WHERE kind=0 AND verified_container IS NOT NULL)"""
    with closing(readonly(profile / "dekzer-library.sqlite3")) as db:
        while not stop.is_set():
            counts = db.execute(sql).fetchone()
            ms = (performance_counter() - start) * 1000 / frequency
            for key, n in zip(("registered", "committed", "release", "reconciled", "verified"), counts):
                if n:
                    metrics.setdefault(key, round(ms, 2))
            if counts[1]:
                first.set()
            if counts[3]:
                return dict(tracks=counts[1], releasesOrDiscs=counts[2], verifiedSources=counts[4])
            stop.wait(0.025)
    raise RuntimeError("Collection reconciliation did not finish")


def report_trace(output, start, play, interactions):
    stages = {}
    frequency = counter_frequency()
    with (output / "stages.csv").open(newline="") as stream:
        for row in csv.DictReader(stream):
            event = row["stage"]
            tick = int(row["qpc"])
            if event == "first_indexed_title" and tick >= start:
                stages.setdefault("firstVisibleMs", (tick - start) * 1000 / frequency)
            if event == "first_output_pcm" and tick >= play:
                stages.setdefault("playToNonzeroOutputMs", (tick - play) * 1000 / frequency)
            for name, (action, stage) in interactions.items():
                if event == stage and tick >= action:
                    stages.setdefault(name, (tick - action) * 1000 / frequency)
            if event == "output_latency":
                stages["maxEndpointXruns"] = max(stages.get("maxEndpointXruns", 0), int(row["detail"]))
            if event == "audio_trace_dropped":
                stages["traceDrops"] = stages.get("traceDrops", 0) + int(row["value"])
    assert {"playToNonzeroOutputMs", "firstVisibleMs", *interactions} <= stages.keys(), stages
    return stages


def journey(args):
    verify_worker()
    out, root = args.output, args.collection
    if root == out or root in out.parents:
        raise ValueError("Choose an evidence directory outside the source collection")
    out.mkdir(parents=True, exist_ok=False)
    profile = out / "profile"
    profile.mkdir()
    os.environ.update(DEKZER_QUALIFY_FIXTURE_ROOT=str(root), DEKZER_PLAYBACK_TRACE=str(out / "trace.csv"),
                      DEKZER_PRESENTATION_STAGES=str(out / "stages.csv"))
    with args.exe.open("rb") as binary:
        report = {"executableSha256": hashlib.file_digest(binary, "sha256").hexdigest()}
    settings = workspace(root)
    if args.production:
        settings.update(volume=0.0, folder=str(root))
        (profile / "workspace-v1.json").write_text(json.dumps(settings), encoding="utf-8")
        with (out / "native.log").open("w") as log:
            app = subprocess.Popen([args.exe], env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile)),
                                   stdout=log, stderr=subprocess.STDOUT)
    else:
        app = launch(args.exe, profile, settings)
    stop, first = Event(), Event()
    interactions = {}
    try:
        hwnd = wait_for(app)
        report["dpi"] = resize(hwnd, 1350, 850)
        click(app, "Panel menu")
        hwnd, point = wait_for(app, "Add Folder to Library")
        before_io = io_bytes(app)
        start = performance_counter()
        click_control(hwnd, point)
        elapsed = report["catalogMs"] = {}
        with ThreadPoolExecutor(max_workers=1) as executor:
            observer = executor.submit(observe_catalog, profile, start, stop, first, elapsed)
            try:
                if not first.wait(240):
                    raise TimeoutError("No catalog Track committed")
                if args.idle:
                    observer.result(timeout=360)
                    wait_for(app, "Library tracks")
                with closing(readonly(profile / "dekzer-analysis.sqlite3")) as db:
                    report["implicitAnalysisRequests"] = db.execute("SELECT count(*) FROM requests").fetchone()[0]
                    assert report["implicitAnalysisRequests"] == 0
                    if args.analysis:
                        click(app, "Analyze Library")
                        until = time.monotonic() + 15
                        while not db.execute("SELECT 1 FROM jobs WHERE state='running' LIMIT 1").fetchone():
                            if time.monotonic() >= until:
                                raise TimeoutError("No analysis job ran")
                            time.sleep(.025)
                with closing(readonly(profile / "dekzer-library.sqlite3")) as db:
                    # Preserve authored pre-track audio, which can consist
                    # entirely of digital silence. Exercise a numbered chapter
                    # or a whole recording for the independent PCM measurement.
                    title, album, path, tick, source = db.execute("""SELECT t.title,t.album,f.path,t.start_tick,t.source
                        FROM tracks t JOIN files f ON f.id=t.source WHERE t.present AND t.part>=0
                        ORDER BY t.id LIMIT 1""").fetchone()
                if args.idle:
                    open_filter(app, hwnd)
                    filter_rows(app, hwnd, track_filter(title, album))
                hwnd, point = wait_for(app, title, min_x=catalog_left(hwnd), timeout=15)
                report["playTargetObservedMs"] = (performance_counter() - start) * 1000 / counter_frequency()
                if not args.idle and not args.analysis:
                    report["firstVisibleUpperMs"] = report["playTargetObservedMs"]
                play = performance_counter()
                click_control(hwnd, point)
                click_control(hwnd, point)
                report["playDuringIngestion"] = not observer.done()
                if not args.idle:
                    assert report["playDuringIngestion"]
                time.sleep(1.5)
                screenshot(hwnd, out / "activity-private.png")
                if args.analysis:
                    with closing(readonly(profile / "dekzer-analysis.sqlite3")) as db:
                        report["analysisRunningDuringPlayback"] = db.execute(
                            "SELECT EXISTS(SELECT 1 FROM jobs WHERE state='running')").fetchone()[0] == 1
                    open_filter(app, hwnd)
                    filter_rows(app, hwnd, "zxqnomatchingrecordingqzx")
                    wait_for(app, "No matching tracks indexed yet", min_x=catalog_left(hwnd))
                    filter_rows(app, hwnd, track_filter(title, album))
                    search = performance_counter()
                    wait_for(app, f"{title} · Now playing", min_x=catalog_left(hwnd))
                    report["searchToRowUpperMs"] = (performance_counter() - search) * 1000 / counter_frequency()
                    filter_rows(app, hwnd, "")
                    hwnd, rail = wait_for(app, "Playback position")
                    interactions["seekToReconcileMs"] = (performance_counter(), "seek_reconcile")
                    click_control(hwnd, rail)
                    click(app, "View: Tracks", min_x=catalog_left(hwnd))
                    click(app, "Releases", role="MenuItem")
                    wait_for(app, "Release", min_x=catalog_left(hwnd))
                    click(app, "View: Releases", min_x=catalog_left(hwnd))
                    click(app, "Tracks", role="MenuItem")
                    with closing(readonly(profile / "dekzer-library.sqlite3")) as db:
                        other, other_album = db.execute("""SELECT title,album FROM tracks
                            WHERE present AND part>=0 AND source!=? AND title!=? ORDER BY id LIMIT 1""",
                            (source, title)).fetchone()
                    open_filter(app, hwnd)
                    filter_rows(app, hwnd, track_filter(other, other_album))
                    hwnd, target = wait_for(app, other, min_x=catalog_left(hwnd))
                    interactions["switchToVoiceOpenMs"] = (performance_counter(), "voice_open_position")
                    click_control(hwnd, target)
                    click_control(hwnd, target)
                    wait_for(app, f"{other} · Now playing", min_x=catalog_left(hwnd))
                    report["interactionDuringIngestion"] = not observer.done()
                    assert report["interactionDuringIngestion"]
                report.update(observer.result(timeout=360))
            finally:
                stop.set()
        report["memory"] = process_memory(app)
        report["cpuSeconds"] = process_cpu(app)
        report["processIo"] = {k: v - before_io[k] for k, v in io_bytes(app).items()}
    finally:
        close(app)
    if args.idle:
        saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]["queue"]
        played = saved["entries"][saved["current"]]["track"]
        assert Path(played["source"]) == Path(path) and (played.get("cue") or {}).get("start_tick") == tick
    if not args.production:
        report.update(report_trace(out, start, play, interactions))
        if not args.idle:
            assert (play - start) * 1000 / counter_frequency() + report["playToNonzeroOutputMs"] < elapsed["reconciled"]
        with (out / "trace.csv").open(newline="") as stream:
            rows = list(csv.DictReader(stream))
            for key in ("device_errors", "decode_errors"):
                report[key] = sum(int(row[key]) for row in rows)
            for key in ("navigation_to_rows_max_us", "browser_render_max_us", "foreground_lag_max_us"):
                report[key] = max((int(row[key]) for row in rows), default=0)
        if args.analysis:
            for key, (action, _) in interactions.items():
                assert (action - start) * 1000 / counter_frequency() + report[key] < elapsed["reconciled"]
    with closing(readonly(profile / "dekzer-analysis.sqlite3")) as db:
        report["completedAnalysisProducts"] = db.execute("SELECT count(*) FROM artifacts").fetchone()[0]
    (out / "report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    if not args.production:
        assert report.get("maxEndpointXruns") == 0 and report["device_errors"] == report["decode_errors"] == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("collection", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--production", action="store_true", help="Exercise the volume-muted production player without qualification traces")
    mode.add_argument("--idle", action="store_true", help="Wait for ingestion to finish before playback")
    mode.add_argument("--analysis", action="store_true", help="Request analysis while ingestion runs")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    personal = (Path(os.environ["LOCALAPPDATA"]) / "Dekzer").resolve()
    if args.output == personal or personal in args.output.parents:
        parser.error("Use an isolated evidence directory outside the personal profile")
    if args.output.exists() or args.collection == args.output or args.collection in args.output.parents:
        parser.error("Use a new private evidence directory outside the collection")
    if args.worker:
        verify_worker()
        try:
            journey(args)
        except Exception:
            if args.output.is_dir():
                (args.output / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 660)
        print((args.output / "report.json").read_text(encoding="utf-8"))
