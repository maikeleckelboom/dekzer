"""Exercise synchronized playback glyphs, or measure steady playback without UI Automation.

Run with a qualification player, fixture test executable and a fresh output directory.
Use --benchmark for a matched baseline or candidate sample. Add --sustained to
measure later playback. --stages enables the presentation trace for separate runs.
"""
import argparse
from collections import Counter
from contextlib import closing
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import sys
import time
import traceback

from capture_music_presentation import seed, settings
from capture_interface import modified_key
from capture_reference_workspaces import browser, client_point, named_controls, resize, split
from private_desktop import run, verify_worker
from qualify_browser_marks import samples
from qualify_music_browser import click, close, launch, panel, right_click, tabs, wait_for
from qualify_spectrum import (GpuTime, W, click_control, kernel, print_window, sample,
                              thread_seconds, user32, worker_thread)
from qualify_waveform import counter_frequency, gpu_memory, performance_counter
from qualify_waveform_loading import hash_file, write_json
from qualify_waveform_motion import intervals_ms, quantiles, records
from workspace_layout import LAYOUT_VERSION


def trace_rows(trace):
    return [row for row in samples(trace) if all(row.values())] if trace.exists() else []


def wait_trace(process, trace, predicate, timeout=18):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and process.poll() is None:
        rows = trace_rows(trace)
        if predicate(rows):
            return rows
        time.sleep(0.1)
    raise AssertionError(f"Playback trace did not reach the expected state in {trace}")


def benchmark(process, trace, hwnd, output, result, sustained):
    wait_trace(process, trace, lambda rows: any(int(row["track_pages"]) for row in rows))
    # Logical coordinates in the seeded 1240 x 780 grouped layout. Connecting
    # UI Automation before measurement changes GPUI's accessibility workload.
    point = client_point(hwnd, 297, 337)
    click_control(hwnd, point)
    click_control(hwnd, point)
    warmup, duration = (30, 30) if sustained else (3, 10)
    wait_trace(process, trace, lambda rows: len(rows) >= warmup and
               all(int(row["callbacks"]) > 0 for row in rows[-warmup:]), timeout=warmup + 15)
    result["warmup_intervals"] = warmup
    kernel.OpenThread.restype = W.HANDLE
    thread = W.HANDLE(kernel.OpenThread(0x0800, False, user32.GetWindowThreadProcessId(hwnd, None)))
    if not thread:
        raise ctypes.WinError()
    analysis_threads = [handle for name in ("dekzer-waveform", "waveform-evidence")
                        if (handle := worker_thread(process.pid, name))]
    try:
        gpu = GpuTime(process.pid)
        first_analysis = sum(map(thread_seconds, analysis_threads))
        start = len(trace_rows(trace))
        before = sample(process, thread)
        first_tick = performance_counter()
        time.sleep(duration)
        last_tick = performance_counter()
        after = sample(process, thread)
        rows = trace_rows(trace)[start:]
        last_analysis = sum(map(thread_seconds, analysis_threads))
        result["busiest_gpu_engine_percent"] = gpu.finish()
        result["gpu_memory"] = gpu_memory(process.pid)
    finally:
        kernel.CloseHandle(thread)
        for handle in analysis_threads:
            kernel.CloseHandle(handle)
    elapsed = after[0] - before[0]
    result["cpu_percent_of_one_core"] = round(100 * (after[1] - before[1]) / elapsed, 2)
    result["window_thread_percent_of_one_core"] = round(100 * (after[2] - before[2]) / elapsed, 2)
    result["waveform_analysis_percent_of_one_core"] = (
        round(100 * (last_analysis - first_analysis) / elapsed, 3) if analysis_threads else None)
    result["private_mib"] = [round(before[3], 1), round(after[3], 1)]
    result["qpc"] = [first_tick, last_tick]
    result["qpc_frequency"] = counter_frequency()
    assert duration - 2 <= len(rows) <= duration + 1, (duration, [row["ms"] for row in rows])
    assert all(int(row["callbacks"]) > 0 for row in rows), rows
    keys = ("browser_prepaints", "indicator_frames", "indicator_paints", "indicator_requests",
            "indicator_atlases", "indicator_uploads", "indicator_copies", "track_pages",
            "track_listings", "callbacks", "decode_errors", "device_errors", "wave_gpu_errors")
    result["seconds"] = elapsed
    result["samples"] = {key: [int(row[key]) for row in rows] for key in keys if key in rows[0]}
    print_window(hwnd).save(output / "playing.png")
    wait_for(process, "Pause")
    wait_for(process, "Now playing · 2")
    assert not any(int(row[k]) for row in rows for k in ("track_pages", "track_listings",
                   "decode_errors", "device_errors", "wave_gpu_errors")), rows
    assert sum(int(row["browser_prepaints"]) for row in rows) <= 2 * len(rows), rows
    if "indicator_frames" in rows[0]:
        assert all((int(row["indicator_frames"]) > 0) != result["reduced_motion"] for row in rows), rows
    if "indicator_requests" in rows[0] and sustained:
        assert max(result["samples"]["indicator_frames"]) <= 27, rows
        assert not sum(result["samples"]["indicator_uploads"]), rows


# Track glyph and leading ancestor slots at 144 DPI in the grouped fixture.
BOXES = ((335, 363, 375, 399), (338, 267, 375, 303), (418, 178, 434, 214))
DISC_ICONS = (BOXES[1], (338, 507, 375, 551))


def heights(image, box, dpi):
    crop = image.crop(tuple(round(v * dpi / 144) for v in box)).convert("RGB")
    # Recover foreground coverage over each copy's own background. Selection
    # changes the row's background and the three crops start at different x.
    bg = crop.getpixel((0, 0))
    delta = [accent - channel for accent, channel in zip((145, 175, 203), bg)]
    threshold = sum(d * d for d in delta) * 0.46
    columns = []
    for x in range(crop.width):
        columns.append(sum(sum((v - b) * d for v, b, d in zip(crop.getpixel((x, y)), bg, delta))
                           > threshold for y in range(crop.height)))
    bars, peak = [], 0
    for height in [*columns, 0]:
        if height:
            peak = max(peak, height)
        elif peak:
            bars.append(peak)
            peak = 0
    return tuple(bars)


def poses(hwnd, dpi, output, name, disc_icons, *, pillars=False, reduced=False):
    frames = []
    deadline = time.monotonic() + 6
    while len(frames) < 8 and time.monotonic() < deadline:
        image = print_window(hwnd)
        # PrintWindow occasionally misses entire text/sprite batches. Check
        # the adjacent titles and the release's green fixture artwork before
        # accepting this capture as a complete rendering of the table.
        titles = ((394, 367, 494, 394), (395, 274, 444, 309), (424, 178, 537, 213))
        extrema = [image.crop(tuple(round(v * dpi / 144) for v in box)).convert("L").getextrema()
                   for box in titles]
        art_box = tuple(round(v * dpi / 144) for v in (346, 177, 416, 249))
        art = image.crop(art_box).convert("RGB")
        if max(g - b for _, g, b in art.getdata()) < 50 or any(high - low < 50 for low, high in extrema):
            image.save(output / f"{name}-incomplete.png")
            time.sleep(0.06)
            continue
        if not frames:
            image.save(output / f"{name}.png")
            assert tuple(heights(image, box, dpi) for box in DISC_ICONS) == disc_icons, name
        track, disc, release = [heights(image, box, dpi) for box in BOXES]
        if len(track) != (2 if pillars else 5) or disc != disc_icons[0] or release:
            image.save(output / f"{name}-unexpected.png")
        assert len(track) == (2 if pillars else 5) and disc == disc_icons[0] and not release, (
            name, track, disc, release)
        frames.append(track)
        time.sleep(0.06)
    assert len(frames) == 8, (name, frames)
    unique = len(set(frames))
    if pillars or reduced:
        assert unique == 1, (name, frames)
        expected = (12, 12) if pillars else (4, 9, 15, 11, 5)
        assert all(abs(h - units * 18 / 20 * dpi / 96) <= 1.5
                   for h, units in zip(frames[0], expected)), (name, frames)
    else:
        assert unique >= 3, (name, frames)
    return frames


def scroll(hwnd, delta, count):
    p = client_point(hwnd, 406, 260)
    for _ in range(count):
        user32.SendMessageW(hwnd, 0x020A, (delta & 0xffff) << 16, (p.y << 16) | (p.x & 0xffff))
        time.sleep(0.04)


def clipped_row(hwnd, dpi, output):
    # In the short grouped table, move the playing row's center behind the
    # column headings. Sample both sides of the body's top clipping edge.
    scroll(hwnd, -15, 15)
    time.sleep(0.3)
    edge = round(288 * dpi / 144)
    left, top, right, bottom = (round(v * dpi / 144) for v in (338, 279, 370, 310))
    shapes = set()
    for i in range(10):
        image = print_window(hwnd)
        if i == 0:
            image.save(output / "partially-clipped.png")
        crop = image.crop((left, top, right, bottom)).convert("RGB")
        pixels = tuple((x, y + top) for y in range(crop.height) for x in range(crop.width)
                       if sum(abs(v - c) for v, c in zip(crop.getpixel((x, y)), (145, 175, 203))) < 75)
        assert all(y >= edge for _, y in pixels), "Playback glyph crossed the table heading"
        if pixels and min(y for _, y in pixels) == edge:
            shapes.add(pixels)
        time.sleep(0.08)
    assert len(shapes) > 1, "The partially visible row must continue animating"


def steady(process, trace, key, active):
    start = len(trace_rows(trace))
    wait_trace(process, trace, lambda rows: len(rows) >= start + 3 and
               all((int(row[key]) > 0) == active for row in rows[-2:]))


def set_filter(process, text):
    hwnd = click(process, "Filter this view", role="Edit")
    modified_key(hwnd, 0x11, ord("A"))
    for char in text:
        user32.SendMessageW(hwnd, 0x0102, ord(char), 1)


def capture_marker(hwnd, dpi, output, name, box, strokes=None):
    for _ in range(12):
        image = print_window(hwnd)
        bands = heights(image, box, dpi)
        if bands and (strokes is None or len(bands) == strokes):
            image.save(output / f"{name}.png")
            return image
        image.save(output / f"{name}-incomplete.png")
        time.sleep(0.06)
    raise AssertionError(f"Native capture missed the {name} marker")


def journey(process, trace, hwnd, dpi, output, result):
    reduced = result["reduced_motion"]
    _, title = wait_for(process, "Slow Build")
    idle = capture_marker(hwnd, dpi, output, "idle-disc-icons", DISC_ICONS[1])
    disc_icons = tuple(heights(idle, box, dpi) for box in DISC_ICONS)
    assert all(disc_icons), disc_icons
    click_control(hwnd, title)
    click_control(hwnd, title)
    wait_for(process, "Now playing · 2")
    result["playing"] = poses(hwnd, dpi, output, "playing", disc_icons, reduced=reduced)
    click(process, "Overture")
    result["selected_sibling"] = poses(hwnd, dpi, output, "selected-sibling", disc_icons, reduced=reduced)
    click(process, "Pause")
    wait_for(process, "Paused · 2")
    steady(process, trace, "indicator_frames", False)
    result["paused"] = poses(hwnd, dpi, output, "paused", disc_icons, pillars=True)
    click(process, "Play")
    wait_for(process, "Now playing · 2")
    user32.ShowWindow(hwnd, 6)
    steady(process, trace, "indicator_frames", False)
    user32.ShowWindow(hwnd, 9)
    steady(process, trace, "indicator_frames", not reduced)
    result["restored"] = poses(hwnd, dpi, output, "restored", disc_icons, reduced=reduced)

    resize(hwnd, 1240, 440)
    steady(process, trace, "indicator_frames", False)
    image = capture_marker(hwnd, dpi, output, "track-below-viewport", BOXES[1], 1)
    assert heights(image, BOXES[1], dpi) != disc_icons[0]
    assert not heights(image, BOXES[2], dpi)
    if not reduced:
        clipped_row(hwnd, dpi, output)
    scroll(hwnd, -120, 20)
    steady(process, trace, "indicator_frames", False)
    assert int(trace_rows(trace)[-1]["callbacks"]) > 0
    print_window(hwnd).save(output / "offscreen.png")
    scroll(hwnd, 120, 20)
    resize(hwnd, 1240, 780)
    steady(process, trace, "indicator_frames", not reduced)
    result["after_scroll"] = poses(hwnd, dpi, output, "after-scroll", disc_icons, reduced=reduced)

    set_filter(process, "title:Overture")
    steady(process, trace, "indicator_frames", False)
    assert int(trace_rows(trace)[-1]["callbacks"]) > 0
    image = capture_marker(hwnd, dpi, output, "grouped-disc-fallback", BOXES[1], 1)
    assert heights(image, BOXES[1], dpi) != disc_icons[0]
    assert not heights(image, BOXES[2], dpi)
    click(process, "Pause")
    steady(process, trace, "indicator_frames", False)
    capture_marker(hwnd, dpi, output, "grouped-disc-fallback-paused", BOXES[1], 2)
    set_filter(process, "long form")
    wait_for(process, "Paused · 2")
    click(process, "Play")
    steady(process, trace, "indicator_frames", not reduced)
    result["grouped_disc_fallback"] = ["track below viewport", "track filtered out"]

    _, interlude = wait_for(process, "Interlude")
    right_click(hwnd, interlude)
    click(process, "Play Only This Track")
    wait_for(process, "Now playing · 4")
    client = W.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(client))
    click_control(hwnd, client_point(hwnd, client.right * 96 / dpi - 8, client.bottom * 96 / dpi - 14))
    wait_for(process, "Play", timeout=25)
    steady(process, trace, "indicator_frames", False)
    image = print_window(hwnd)
    image.save(output / "finished.png")
    assert heights(image, BOXES[1], dpi) == disc_icons[0]
    assert not heights(image, BOXES[2], dpi)
    wait_for(process, "4")
    result["finished"] = True


def other_views(exe, profile, root, albums, output):
    release = dict(root=root, id=albums["Long Form (CD1)"], title="Long Form")
    page = settings(dict(location=dict(Release=release)), {})
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(output / "release.csv")
    process = launch(exe, profile, page)
    try:
        hwnd = wait_for(process)
        resize(hwnd, 1240, 780)
        _, track = wait_for(process, "2, Slow Build, 5:44")
        click_control(hwnd, track)
        click_control(hwnd, track)
        wait_for(process, "2, Slow Build, 5:44 · Now playing")
        wait_for(process, "Disc 1, 4 tracks  ·  17:06 · Now playing")
        wait_for(process, "Long Form · Now playing", role="Text")
        print_window(hwnd).save(output / "release-page.png")
        click(process, "Releases")
        wait_for(process, "Tidal")
        wait_for(process, "Long Form · Now playing")
        print_window(hwnd).save(output / "releases-playing.png")
        click(process, "Pause")
        wait_for(process, "Long Form · Paused")
        print_window(hwnd).save(output / "releases-paused.png")
    finally:
        close(process)
    tree = settings(dict(location=dict(Library=root), mode="tree"), {})
    trace = output / "tree.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, profile, tree)
    try:
        hwnd = wait_for(process)
        dpi = resize(hwnd, 1240, 780)
        click(process, "Expand Meridian Collective - Long Form")
        click(process, "Expand Long Form")
        click(process, "Expand CD 1")
        _, track = wait_for(process, "Slow Build")
        click_control(hwnd, track)
        click_control(hwnd, track)
        for owner in ("Slow Build", "Disc 1", "Long Form"):
            wait_for(process, f"{owner} · Now playing")
        print_window(hwnd).save(output / "tree-playing.png")
        click(process, "Collapse CD 1")
        wait_for(process, "Disc 1 · Now playing")
        steady(process, trace, "indicator_frames", False)
        assert int(trace_rows(trace)[-1]["callbacks"]) > 0
        print_window(hwnd).save(output / "tree-disc-fallback.png")
        click(process, "Collapse Long Form")
        wait_for(process, "Long Form · Now playing")
        release_marker = (399, 388, 425, 419)
        trailing = (534, 388, 561, 419)
        image = capture_marker(hwnd, dpi, output, "tree-release-fallback", release_marker, 1)
        assert not heights(image, trailing, dpi), "Tree fallback left a trailing marker"
        click(process, "Pause")
        wait_for(process, "Long Form · Paused")
        image = capture_marker(hwnd, dpi, output, "tree-release-fallback-paused", release_marker, 2)
        assert not heights(image, trailing, dpi), "Tree fallback left a trailing marker"
        click(process, "Expand Long Form")
        click(process, "Expand CD 1")
        click(process, "Play")
        wait_for(process, "Slow Build · Now playing")
        steady(process, trace, "indicator_frames", True)
        click(process, "Pause")
        for owner in ("Slow Build", "Disc 1", "Long Form"):
            wait_for(process, f"{owner} · Paused")
        print_window(hwnd).save(output / "tree-paused.png")
        click(process, "Collapse Long Form")
        _, outside = wait_for(process, "Opening Notes")
        click_control(hwnd, outside)
        click_control(hwnd, outside)
        wait_for(process, "Opening Notes · Now playing")
        wait_for(process, "Long Form")
        capture_marker(hwnd, dpi, output, "tree-type-icon-restored", release_marker)
    finally:
        close(process)


def repeated_occurrences(exe, profile, output):
    with closing(sqlite3.connect(profile / "dekzer-library.sqlite3")) as db, db:
        track, = db.execute("SELECT id FROM tracks WHERE title='Slow Build' AND present").fetchone()
        playlist = db.execute(
            "INSERT INTO playlists(name,created_at,modified_at) VALUES('Playback occurrences',0,0)"
        ).lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(playlist, track, i) for i in range(2)])
    saved = settings(dict(location=dict(Playlist=playlist)), {})
    trace = output / "occurrences.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, profile, saved)
    try:
        hwnd, _ = wait_for(process, "Slow Build")
        resize(hwnd, 1240, 780)
        tracks = sorted({row["y"]: row for row in named_controls(hwnd) if row["name"] == "Slow Build"}.values(),
                        key=lambda row: row["y"])
        assert len(tracks) == 2, tracks
        for i, row in enumerate(tracks, 1):
            point = W.POINT(row["x"] + row["width"] // 2, row["y"] + row["height"] // 2)
            click_control(hwnd, point)
            click_control(hwnd, point)
            wait_for(process, "Slow Build · Now playing", min_y=row["y"] - 3)
            active = [cell for cell in named_controls(hwnd) if cell["name"] == "Slow Build · Now playing"]
            assert active and {cell["y"] for cell in active} == {row["y"]}, active
            print_window(hwnd).save(output / f"occurrence-{i}.png")
        click(process, "Pause")
        wait_for(process, "Slow Build · Paused", min_y=tracks[-1]["y"] - 3)
        paused = [cell for cell in named_controls(hwnd) if cell["name"] == "Slow Build · Paused"]
        assert paused and {cell["y"] for cell in paused} == {tracks[-1]["y"]}, paused
    finally:
        close(process)
    return len(tracks)


def independent_browsers(exe, profile, root, output):
    grouped = panel("browser", 1,
                    current=dict(location=dict(Library=root), mode="tracks", query="long form"),
                    prefs=dict(mode="tracks", grouped=True))
    settings = dict(
        layout=dict(version=LAYOUT_VERSION, center=split(0, [620, 620],
                    tabs(grouped),
                    tabs(browser(2, root, "tracks", filtered="long form")))),
        workspace=dict(active=1), window=dict(close_to_tray=False), volume=0.0,
    )
    trace = output / "independent-browsers.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, profile, settings)
    try:
        hwnd = wait_for(process)
        resize(hwnd, 1240, 780)
        _, left = wait_for(process, "Slow Build")
        wait_for(process, "Slow Build", min_x=left.x + 300)
        click_control(hwnd, left)
        click_control(hwnd, left)
        _, left_owner = wait_for(process, "Now playing · 2")
        wait_for(process, "Slow Build · Now playing", min_x=left_owner.x + 300)
        steady(process, trace, "indicator_frames", True)
        rows = trace_rows(trace)
        assert sum(int(row["indicator_atlases"]) for row in rows) == 1
        assert max(int(row["indicator_frames"]) for row in rows[-2:]) <= 27
        print_window(hwnd).save(output / "independent-browsers.png")
    finally:
        close(process)


def exercise(args):
    desktop = verify_worker()
    args.output.mkdir(parents=True, exist_ok=False)
    profile = args.output / "profile"
    root, albums = seed(args.test_exe, profile)
    trace = args.output / "playback.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    os.environ.pop("DEKZER_PRESENTATION_STAGES", None)
    os.environ.pop("DEKZER_QUALIFY_REDUCED_MOTION", None)
    if args.reduced_motion:
        os.environ["DEKZER_QUALIFY_REDUCED_MOTION"] = "1"
    if args.stages:
        os.environ["DEKZER_PRESENTATION_STAGES"] = str(args.output / "stages.csv")
    grouped = settings(dict(location=dict(Library=root), mode="tracks", query="long form"), dict(grouped=True))
    process = launch(args.exe, profile, grouped)
    result = dict(executable=str(args.exe), sha256=hash_file(args.exe), desktop=desktop,
                  fixture_sha256=hash_file(args.test_exe),
                  stages=args.stages, reduced_motion=args.reduced_motion)
    try:
        hwnd = wait_for(process)
        result["dpi"] = resize(hwnd, 1240, 780)
        if args.benchmark:
            benchmark(process, trace, hwnd, args.output, result, args.sustained)
        else:
            journey(process, trace, hwnd, result["dpi"], args.output, result)
    finally:
        close(process)
        if args.benchmark and args.stages and "qpc" in result:
            first, last = result["qpc"]
            rows = [row for row in records(args.output / "stages.csv") if first <= row.qpc <= last]
            frequency = result["qpc_frequency"]
            presented = [row.qpc for row in rows if row.stage == "present" and row.detail == 0]
            result["stages_summary"] = dict(
                counts=dict(Counter(row.stage for row in rows)),
                present_return_ms=quantiles(intervals_ms(presented, frequency)),
                window_frame_ms_per_second=round(1000 * sum(
                    row.ticks for row in rows if row.stage == "window_frame") / frequency /
                    result["seconds"], 3),
            )
        write_json(args.output / "result.json", result)
    if args.benchmark:
        saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]["queue"]
        track = saved["entries"][saved["current"]]["track"]
        assert (track["album"], track["title"]) == ("Long Form (CD1)", "Slow Build"), track
    elif not args.reduced_motion:
        other_views(args.exe, profile, root, albums, args.output)
        result["release_page_shelf_and_tree"] = True
        result["repeated_playlist_occurrences"] = repeated_occurrences(args.exe, profile, args.output)
        independent_browsers(args.exe, profile, root, args.output)
        result["independent_browsers"] = True
        write_json(args.output / "result.json", result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--benchmark", action="store_true")
    parser.add_argument("--sustained", action="store_true", help="warm up and measure for 30 seconds each")
    parser.add_argument("--stages", action="store_true")
    parser.add_argument("--reduced-motion", action="store_true")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.sustained and not args.benchmark:
        parser.error("--sustained requires --benchmark")
    if args.worker:
        try:
            exercise(args)
        except BaseException:
            if args.output.exists():
                (args.output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 180)
