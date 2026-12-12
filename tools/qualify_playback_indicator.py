"""Exercise synchronized playback glyphs, or measure steady playback without UI Automation.

Run with a qualification player, fixture test executable and a fresh output directory.
Use --benchmark for a matched baseline or candidate sample. Add --sustained to
measure later playback. --stages enables the presentation trace for separate runs.
--phases repeats a subset of the qualification phases; only a run of every
phase reports `complete: true`. The report records each phase's seconds and
player launches, and the seeding time.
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
from capture_interface import control_rects, modified_key, press
from capture_reference_workspaces import browser, client_point, named_controls, resize, split
from journey_phases import Phases, selection
from private_desktop import run, verify_worker
from qualify_browser_marks import samples
from qualify_identities import until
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
CURRENT = (10, 15, 12)
RESTING = (5, 5, 5)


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


def poses(hwnd, dpi, output, name, disc_icons, *, resting=False, reduced=False):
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
        if len(track) != 5 or disc != disc_icons[0] or release:
            image.save(output / f"{name}-unexpected.png")
        assert len(track) == 5 and disc == disc_icons[0] and not release, (
            name, track, disc, release)
        frames.append(track)
        time.sleep(0.06)
    assert len(frames) == 8, (name, frames)
    unique = len(set(frames))
    if resting or reduced:
        assert unique == 1, (name, frames)
        expected = (4,) * 5 if resting else (4, 9, 15, 11, 5)
        assert all(abs(h - units * 18 / 20 * dpi / 96) <= 1.5
                   for h, units in zip(frames[0], expected)), (name, frames)
    else:
        assert unique >= 3, (name, frames)
    return frames


def scroll(hwnd, delta, count, point=None):
    p = point or client_point(hwnd, 406, 260)
    for _ in range(count):
        user32.SendMessageW(hwnd, 0x020A, (delta & 0xffff) << 16, (p.y << 16) | (p.x & 0xffff))
        time.sleep(0.04)


def table_rows(controls, grid):
    return [row for row in controls if row["kind"] == "DataItem"
            and row["x"] == grid["x"] and row["width"] == grid["width"]
            and grid["y"] < row["y"] < grid["y"] + grid["height"]]


def visible_table(hwnd):
    controls = named_controls(hwnd)
    grid = next(row for row in controls if row["kind"] == "DataGrid" and row["name"] == "Track list")
    return grid, table_rows(controls, grid)


def playing_track(rows):
    return next((row for row in rows if "Slow Build" in row["name"] and "Now playing" in row["name"]), None)


def scrolling_playlist(profile):
    """Place Slow Build after enough real playlist occurrences to scroll it below the viewport."""
    with closing(sqlite3.connect(profile / "dekzer-library.sqlite3")) as db, db:
        tracks = dict(db.execute(
            "SELECT title,id FROM tracks WHERE present AND title IN ('Mirror Hall','Overture','Slow Build','Interlude')"
        ))
        assert set(tracks) == {"Mirror Hall", "Overture", "Slow Build", "Interlude"}, tracks
        playlist = db.execute(
            "INSERT INTO playlists(name,created_at,modified_at) VALUES('Playback clipping',0,0)"
        ).lastrowid
        entries = [tracks["Mirror Hall"]] + [tracks["Overture"]] * 39 + [tracks["Slow Build"]]
        entries.extend([tracks["Interlude"]] * 40)
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(playlist, track, position) for position, track in enumerate(entries)])
    return playlist, len(entries), 40


def scroll_to_track(hwnd, title):
    for step in range(48):
        grid, rows = visible_table(hwnd)
        target = next((row for row in rows if title in row["name"]), None)
        if target is not None and target["y"] + target["height"] <= grid["y"] + grid["height"]:
            return grid, target, step
        point = W.POINT(grid["x"] + grid["width"] // 2, grid["y"] + grid["height"] // 2)
        scroll(hwnd, -120, 1, point)
    raise AssertionError(f"Could not scroll the {title!r} playlist row into view")


def scroll_playing_track_below_viewport(hwnd, before, playlist_rows, target_position):
    grid, rows = visible_table(hwnd)
    assert rows, (grid, rows)
    body_top = min(row["y"] for row in rows)
    assert "Mirror Hall" in rows[0]["name"] and rows[0]["y"] == body_top, rows[:3]
    after = playing_track(rows)
    assert after is None or after["y"] >= grid["y"] + grid["height"], (grid, after)
    assert target_position >= len(rows), (target_position, rows)
    geometry = dict(grid=grid, body_top=body_top, before=before, after=after,
                    playlist_rows=playlist_rows, target_position=target_position, first_visible=rows[0])
    return geometry


def clipped_row(hwnd, output, geometry):
    """Scroll the playing row behind the measured first data row and observe its clipping."""
    grid = geometry["grid"]
    edge = geometry["body_top"]
    full_height = geometry["before"]["height"]
    point = W.POINT(grid["x"] + grid["width"] // 2, grid["y"] + grid["height"] // 2)
    frame = W.RECT()
    if ctypes.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, ctypes.byref(frame), ctypes.sizeof(frame)):
        raise ctypes.WinError()
    scale = ctypes.windll.user32.GetDpiForWindow(hwnd) / 96
    marker_width = round(72 * scale)
    top = max(0, edge - round(12 * scale))
    bottom = edge + full_height

    def sample(row):
        image = print_window(hwnd)
        left = row["x"] - frame.left
        x1 = min(left + marker_width, row["x"] + row["width"] - frame.left)
        y0, y1 = top - frame.top, bottom - frame.top
        crop = image.crop((left, y0, x1, y1)).convert("RGB")
        points = tuple(
            (x + row["x"], y + top)
            for y in range(crop.height)
            for x in range(crop.width)
            if sum(abs(value - color) for value, color in zip(crop.getpixel((x, y)), (145, 175, 203))) < 75
        )
        return image, points

    for coarse_step in range(48):
        grid, rows = visible_table(hwnd)
        row = playing_track(rows)
        if row is not None and row["y"] <= edge + full_height:
            break
        point = W.POINT(grid["x"] + grid["width"] // 2, grid["y"] + grid["height"] // 2)
        scroll(hwnd, -120, 1, point)
    else:
        raise AssertionError(f"Could not scroll the playing row toward the measured clip edge: {grid, row}")

    for step in range(320):
        scroll(hwnd, -5, 1, point)
        controls = named_controls(hwnd)
        grid = next(row for row in controls if row["kind"] == "DataGrid" and row["name"] == "Track list")
        row = playing_track(table_rows(controls, grid))
        if row is None:
            break
        visible_height = min(row["y"] + row["height"], grid["y"] + grid["height"]) - max(row["y"], edge)
        if not 0 < visible_height < full_height:
            continue

        image, points = sample(row)
        above = [(x, y) for x, y in points if y < edge]
        assert not above, ("Playback glyph crossed the table heading", grid, row, above[:8])
        if not any(y == edge for _, y in points):
            continue

        image.save(output / "partially-clipped.png")
        shapes = [points]
        for _ in range(9):
            time.sleep(0.08)
            image, points = sample(row)
            above = [(x, y) for x, y in points if y < edge]
            assert not above, ("Playback glyph crossed the table heading", grid, row, above[:8])
            assert any(y == edge for _, y in points), ("Playback glyph no longer meets the clip edge", grid, row)
            shapes.append(points)
        assert len(set(shapes)) > 1, "The partially visible row must continue animating"
        (output / "clipped-geometry.json").write_text(json.dumps(
            dict(grid=grid, body_top=edge, row=row, full_row_height=full_height,
                 coarse_scroll_steps=coarse_step, upward_scroll_steps=step + 1,
                 dpi=round(scale * 96)), indent=2), encoding="utf-8")
        return dict(grid=grid, body_top=edge, row=row, full_row_height=full_height,
                    coarse_scroll_steps=coarse_step, upward_scroll_steps=step + 1,
                    animation_shapes=len(set(shapes)))
    raise AssertionError(f"Could not place the playing row across the measured table clip edge: {grid, row}")


def steady(process, trace, key, active):
    start = len(trace_rows(trace))
    wait_trace(process, trace, lambda rows: len(rows) >= start + 3 and
               all((int(row[key]) > 0) == active for row in rows[-2:]))


def set_filter(process, text):
    hwnd = click(process, "Filter this view", role="Edit")
    modified_key(hwnd, 0x11, ord("A"))
    if text:
        for char in text:
            user32.SendMessageW(hwnd, 0x0102, ord(char), 1)
    else:
        press(hwnd, 0x08)


def capture_marker(hwnd, dpi, output, name, box, pose=None):
    for _ in range(12):
        image = print_window(hwnd)
        bands = heights(image, box, dpi)
        # Ancestor glyphs occupy a 12 px slot with a 24-unit view box.
        # The current mark has a tall center, all three resting strokes sit low.
        if bands and (pose is None or (len(bands) == len(pose) and all(
                abs(h - units * dpi / 192) <= 1.5 for h, units in zip(bands, pose)))):
            image.save(output / f"{name}.png")
            return image
        image.save(output / f"{name}-incomplete.png")
        time.sleep(0.06)
    raise AssertionError(f"Native capture missed the {name} marker")


def tree_marker_boxes(hwnd, owner, dpi, output):
    rows = [control for control in named_controls(hwnd)
            if control["kind"] == "DataItem" and control["name"] == owner]
    assert rows, f"Visible tree row {owner!r} has no accessible bounds"
    xs, ys = {row["x"] for row in rows}, {row["y"] for row in rows}
    widths = [row["width"] for row in rows]
    heights = [row["height"] for row in rows]
    assert len(xs) == len(ys) == 1 and max(widths) - min(widths) <= 1 \
        and max(heights) - min(heights) <= 1, (owner, rows)
    row_x, row_y, row_height = next(iter(xs)), next(iter(ys)), max(heights)
    rect = W.RECT()
    assert user32.GetWindowRect(hwnd, ctypes.byref(rect))
    visible = W.RECT()
    if ctypes.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, ctypes.byref(visible), ctypes.sizeof(visible)) != 0:
        visible = rect
    scale = dpi / 144

    def normalized_box(offset_x):
        x = row_x - visible.left + round(offset_x * scale)
        y = row_y - visible.top + round(8 * scale)
        width, height = round(26 * scale), min(round(31 * scale), row_height - round(16 * scale))
        assert width > 0 and height > 0, (owner, row_height, dpi)
        return tuple(round(value / scale) for value in (x, y, x + width, y + height))

    boxes = normalized_box(73), normalized_box(208)
    (output / "tree-marker-geometry.json").write_text(json.dumps({
        "owner": owner,
        "dpi": dpi,
        "row_screen_bounds": [row_x, row_y, max(widths), row_height],
        "window_bounds": [rect.left, rect.top, rect.right, rect.bottom],
        "visible_bounds": [visible.left, visible.top, visible.right, visible.bottom],
        "image_boxes": boxes,
    }, indent=2), encoding="utf-8")
    return boxes


def journey(process, trace, hwnd, dpi, output, result):
    reduced = result["reduced_motion"]
    _, title = wait_for(process, "Slow Build")
    idle = capture_marker(hwnd, dpi, output, "idle-disc-icons", DISC_ICONS[1])
    disc_icons = tuple(heights(idle, box, dpi) for box in DISC_ICONS)
    assert all(disc_icons), disc_icons
    result["grouped_geometry"] = grouped_geometry(hwnd, disc_icons)
    click_control(hwnd, title)
    click_control(hwnd, title)
    wait_for(process, "Now playing · 2")
    result["playing"] = poses(hwnd, dpi, output, "playing", disc_icons, reduced=reduced)
    click(process, "Overture")
    result["selected_sibling"] = poses(hwnd, dpi, output, "selected-sibling", disc_icons, reduced=reduced)
    click(process, "Pause")
    wait_for(process, "Paused · 2")
    steady(process, trace, "indicator_frames", False)
    result["paused"] = poses(hwnd, dpi, output, "paused", disc_icons, resting=True)
    click(process, "Play")
    wait_for(process, "Now playing · 2")
    user32.ShowWindow(hwnd, 6)
    steady(process, trace, "indicator_frames", False)
    user32.ShowWindow(hwnd, 9)
    steady(process, trace, "indicator_frames", not reduced)
    result["restored"] = poses(hwnd, dpi, output, "restored", disc_icons, reduced=reduced)

    set_filter(process, "title:Overture")
    steady(process, trace, "indicator_frames", False)
    assert int(trace_rows(trace)[-1]["callbacks"]) > 0
    image = capture_marker(hwnd, dpi, output, "grouped-disc-fallback", BOXES[1], CURRENT)
    assert heights(image, BOXES[1], dpi) != disc_icons[0]
    assert not heights(image, BOXES[2], dpi)
    click(process, "Pause")
    steady(process, trace, "indicator_frames", False)
    capture_marker(hwnd, dpi, output, "grouped-disc-fallback-paused", BOXES[1], RESTING)
    set_filter(process, "long form")
    wait_for(process, "Paused · 2")
    click(process, "Play")
    steady(process, trace, "indicator_frames", not reduced)
    result["grouped_disc_fallback"] = ["track filtered out"]

    _, interlude = wait_for(process, "Interlude")
    right_click(hwnd, interlude)
    click(process, "Play Only This Track")
    wait_for(process, "Now playing · 4")
    slider, = control_rects(hwnd, ["Playback position"])
    seek_end = W.POINT(slider[0] + slider[2] - 2, slider[1] + slider[3] // 2)
    (output / "seek-to-end-geometry.json").write_text(json.dumps(
        dict(dpi=dpi, slider=slider, click=dict(x=seek_end.x, y=seek_end.y)), indent=2), encoding="utf-8")
    click_control(hwnd, seek_end)
    wait_for(process, "Play", timeout=25)
    steady(process, trace, "indicator_frames", False)
    image = print_window(hwnd)
    image.save(output / "finished.png")
    assert heights(image, BOXES[1], dpi) == disc_icons[0]
    assert not heights(image, BOXES[2], dpi)
    wait_for(process, "4")
    result["finished"] = True


def client_origin(hwnd):
    origin = W.POINT(0, 0)
    assert user32.ClientToScreen(hwnd, ctypes.byref(origin))
    return origin.x, origin.y


def grouped_rows(hwnd):
    """The grouped table and its release, Disc 1 and Slow Build rows, when exposed."""
    grid, rows = visible_table(hwnd)
    find = lambda text: next((row for row in rows if text in row["name"]), None)
    return grid, rows, find("Long Form"), find("Disc 1"), find("Slow Build")


def grouped_geometry(hwnd, disc_icons):
    """Where the seeded 1240 x 780 grouped layout draws the rows the fixed
    marker boxes sample, relative to the window's client area."""
    grid, rows, release, disc, track = grouped_rows(hwnd)
    assert release and disc and track and rows[0] is release, [row["name"] for row in rows]
    x, y = client_origin(hwnd)
    relative = lambda row: dict(row, x=row["x"] - x, y=row["y"] - y)
    return dict(dpi=user32.GetDpiForWindow(hwnd), grid=relative(grid), release=relative(release),
                disc=relative(disc), track=relative(track), disc_icons=disc_icons)


def grouped_below_viewport(exe, profile, root, output, geometry, reduced):
    """A short grouped table shows the release and its Disc 1 heading while
    the playing Slow Build, the disc's second Track, lies below the viewport.

    A vertical split gives the browser that height. Its first size is
    calibrated from the row geometry measured in the full-height layout, so
    the fixed marker boxes keep their meaning: the table must start where it
    did there. Playback continues, the hidden glyph stops, the Disc 1 heading
    shows the playing marker instead of its icon and the release slot stays
    empty. Scrolling the Track back into view restores its glyph.
    """
    dpi, disc_icons = geometry["dpi"], tuple(map(tuple, geometry["disc_icons"]))
    boundary = (geometry["disc"]["y"] + geometry["disc"]["height"] + geometry["track"]["y"]) / 2
    height = boundary * 96 / dpi
    current = dict(location=dict(Library=root), mode="tracks", query="long form")
    trace = output / "below-viewport.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    measured_bottoms = []
    for attempt in range(6):
        browser_panel = panel("browser", 1, current=current, prefs=dict(mode="tracks", grouped=True))
        center = split(0, [250, 1190], tabs(panel("library", 2), panel("files", 3)),
                       split(1, [round(height), 900], tabs(browser_panel), tabs(panel("queue", 4))))
        saved = dict(volume=0.0, layout=dict(version=LAYOUT_VERSION, center=center),
                     workspace=dict(active=1), window=dict(close_to_tray=False))
        trace.unlink(missing_ok=True)  # The player only creates a new trace.
        process = launch(exe, profile, saved)
        try:
            hwnd = wait_for(process)
            assert resize(hwnd, 1240, 780) == dpi
            until(lambda: grouped_rows(hwnd)[3], message="the Disc 1 heading is exposed")
            grid, rows, release, disc, track = grouped_rows(hwnd)
            x, y = client_origin(hwnd)
            bottom = grid["y"] + grid["height"] - y
            measured_bottoms.append((round(height), bottom))
            if not (disc["y"] + disc["height"] - y <= bottom <= geometry["track"]["y"]):
                # The panel keeps a minimum height, so a size below it leaves the
                # bottom where it was. Step past it rather than by the shortfall.
                clamped = len(measured_bottoms) > 1 and measured_bottoms[-2][1] == bottom
                height += 64 if clamped else (boundary - bottom) * 96 / dpi
                continue
            assert (grid["x"] - x, grid["y"] - y) == (geometry["grid"]["x"], geometry["grid"]["y"]), (grid, geometry)
            assert release["y"] - y == geometry["release"]["y"], (release, geometry)

            _, target, down = scroll_to_track(hwnd, "Slow Build")
            point = W.POINT(target["x"] + target["width"] // 2, target["y"] + target["height"] // 2)
            click_control(hwnd, point)
            click_control(hwnd, point)
            until(lambda: playing_track(visible_table(hwnd)[1]), message="Slow Build is playing")
            steady(process, trace, "indicator_frames", not reduced)
            for up in range(24):
                grid, rows, release, disc, track = grouped_rows(hwnd)
                if release is not None and release["y"] - y == geometry["release"]["y"]:
                    break
                scroll(hwnd, 120, 1, W.POINT(grid["x"] + grid["width"] // 2, grid["y"] + grid["height"] // 2))
            else:
                raise AssertionError("Could not return the grouped table to its first row")
            playing = playing_track(rows)
            assert disc is not None and disc["y"] + disc["height"] <= grid["y"] + grid["height"], (grid, disc)
            assert playing is None or playing["y"] >= grid["y"] + grid["height"], (grid, playing)
            steady(process, trace, "indicator_frames", False)
            assert int(trace_rows(trace)[-1]["callbacks"]) > 0, "playback continues below the viewport"
            image = capture_marker(hwnd, dpi, output, "track-below-viewport", BOXES[1], CURRENT)
            assert heights(image, BOXES[1], dpi) != disc_icons[0], "Disc 1 shows the playing marker"
            assert not heights(image, BOXES[2], dpi), "the release slot stays empty"

            _, target, _ = scroll_to_track(hwnd, "Slow Build")
            assert playing_track(visible_table(hwnd)[1]), "the playing Track is visible again"
            steady(process, trace, "indicator_frames", not reduced)
            print_window(hwnd).save(output / "track-below-viewport-restored.png")
            measured = dict(grid=grid, disc=disc, playing=playing, browser_height=round(height),
                            calibration=measured_bottoms, scroll_to_play_steps=down,
                            scroll_to_top_steps=up)
            (output / "below-viewport-geometry.json").write_text(json.dumps(measured, indent=2),
                                                                encoding="utf-8")
            return measured
        finally:
            close(process)
    raise AssertionError(f"No browser height kept Disc 1 visible above Slow Build {measured_bottoms}")


def offscreen_and_clipped(exe, profile, output):
    playlist, playlist_rows_count, target_position = scrolling_playlist(profile)
    saved = settings(dict(location=dict(Playlist=playlist)), {})
    trace = output / "offscreen-playlist.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, profile, saved)
    try:
        hwnd = wait_for(process)
        resize(hwnd, 1240, 780)
        grid, rows = visible_table(hwnd)
        first = next(row for row in rows if "Mirror Hall" in row["name"])
        body_top = first["y"]
        grid, target, down_steps = scroll_to_track(hwnd, "Slow Build")
        point = W.POINT(target["x"] + target["width"] // 2, target["y"] + target["height"] // 2)
        click_control(hwnd, point)
        click_control(hwnd, point)
        active = until(lambda: playing_track(visible_table(hwnd)[1]),
                        message="the target playlist occurrence is playing")
        steady(process, trace, "indicator_frames", True)
        print_window(hwnd).save(output / "playlist-target-playing.png")

        for up_steps in range(48):
            grid, rows = visible_table(hwnd)
            if rows and "Mirror Hall" in rows[0]["name"] and rows[0]["y"] == body_top:
                break
            point = W.POINT(grid["x"] + grid["width"] // 2, grid["y"] + grid["height"] // 2)
            scroll(hwnd, 120, 1, point)
        else:
            raise AssertionError(f"Could not return to the first playlist row after scrolling: {grid, rows[:3]}")
        geometry = scroll_playing_track_below_viewport(hwnd, active, playlist_rows_count, target_position)
        assert geometry["body_top"] == body_top, (geometry["body_top"], body_top)
        steady(process, trace, "indicator_frames", False)
        assert int(trace_rows(trace)[-1]["callbacks"]) > 0, "playback continues offscreen"
        print_window(hwnd).save(output / "playlist-target-offscreen.png")
        clipped = clipped_row(hwnd, output, geometry)
        return dict(dpi=user32.GetDpiForWindow(hwnd), offscreen_below=dict(
            geometry=geometry, scroll_to_target_steps=down_steps, scroll_to_start_steps=up_steps),
            partially_clipped=clipped)
    finally:
        close(process)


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
        try:
            wait_for(process, "Disc 1, 4 tracks, 17:06 · Now playing")
        except RuntimeError:
            controls = named_controls(hwnd)
            (output / "release-view-controls.json").write_text(json.dumps(controls, indent=2), encoding="utf-8")
            print_window(hwnd).save(output / "release-view-failure.png")
            raise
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
        click(process, "Expand Disc 1")
        _, track = wait_for(process, "Slow Build")
        click_control(hwnd, track)
        click_control(hwnd, track)
        for owner in ("Slow Build", "Disc 1", "Long Form"):
            wait_for(process, f"{owner} · Now playing")
        print_window(hwnd).save(output / "tree-playing.png")
        click(process, "Collapse Disc 1")
        wait_for(process, "Disc 1 · Now playing")
        steady(process, trace, "indicator_frames", False)
        assert int(trace_rows(trace)[-1]["callbacks"]) > 0
        print_window(hwnd).save(output / "tree-disc-fallback.png")
        click(process, "Collapse Long Form")
        wait_for(process, "Long Form · Now playing")
        release_marker, trailing = tree_marker_boxes(hwnd, "Long Form · Now playing", dpi, output)
        image = capture_marker(hwnd, dpi, output, "tree-release-fallback", release_marker, CURRENT)
        assert not heights(image, trailing, dpi), "Tree fallback left a trailing marker"
        click(process, "Pause")
        wait_for(process, "Long Form · Paused")
        image = capture_marker(hwnd, dpi, output, "tree-release-fallback-paused", release_marker, RESTING)
        assert not heights(image, trailing, dpi), "Tree fallback left a trailing marker"
        click(process, "Expand Long Form")
        click(process, "Expand Disc 1")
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


# Each launches its own player on the seeded profile; only below_viewport
# reads the grouped phase's geometry. Reduced motion runs the first two.
PHASES = ("grouped", "below_viewport", "offscreen_and_clipped", "other_views", "repeated_occurrences",
          "independent_browsers")
REDUCED_PHASES = PHASES[:2]


def exercise(args):
    desktop = verify_worker()
    args.output.mkdir(parents=True, exist_ok=False)
    profile = args.output / "profile"
    seeding = time.perf_counter()
    root, albums = seed(args.test_exe, profile)
    seed_seconds = round(time.perf_counter() - seeding, 2)
    trace = args.output / "playback.csv"
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(trace)
    os.environ.pop("DEKZER_PRESENTATION_STAGES", None)
    os.environ.pop("DEKZER_QUALIFY_REDUCED_MOTION", None)
    if args.reduced_motion:
        os.environ["DEKZER_QUALIFY_REDUCED_MOTION"] = "1"
    if args.stages:
        os.environ["DEKZER_PRESENTATION_STAGES"] = str(args.output / "stages.csv")
    grouped = settings(dict(location=dict(Library=root), mode="tracks", query="long form"), dict(grouped=True))
    result = dict(executable=str(args.exe), sha256=hash_file(args.exe), desktop=desktop,
                  fixture_sha256=hash_file(args.test_exe), seed_seconds=seed_seconds,
                  stages=args.stages, reduced_motion=args.reduced_motion)
    if args.benchmark:
        process = launch(args.exe, profile, grouped)
        try:
            hwnd = wait_for(process)
            result["dpi"] = resize(hwnd, 1240, 780)
            benchmark(process, trace, hwnd, args.output, result, args.sustained)
        finally:
            close(process)
            if args.stages and "qpc" in result:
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
        saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]["queue"]
        track = saved["entries"][saved["current"]]["track"]
        assert (track["album"], track["title"]) == ("Long Form (CD1)", "Slow Build"), track
        return

    names = REDUCED_PHASES if args.reduced_motion else PHASES
    phases = Phases(names, selection(args.phases, names), result, args.output / "result.json")

    def grouped_phase():
        process = launch(args.exe, profile, grouped)
        try:
            hwnd = wait_for(process)
            result["dpi"] = resize(hwnd, 1240, 780)
            journey(process, trace, hwnd, result["dpi"], args.output, result)
        finally:
            close(process)

    def below_viewport():
        result["track_below_viewport"] = grouped_below_viewport(
            args.exe, profile, root, args.output, result["grouped_geometry"], args.reduced_motion)
        result["grouped_disc_fallback"].append("track below viewport")

    def views():
        other_views(args.exe, profile, root, albums, args.output)
        result["release_page_shelf_and_tree"] = True

    def occurrences():
        result["repeated_playlist_occurrences"] = repeated_occurrences(args.exe, profile, args.output)

    def browsers():
        independent_browsers(args.exe, profile, root, args.output)
        result["independent_browsers"] = True

    phases.run("grouped", grouped_phase)
    phases.run("below_viewport", below_viewport)
    if not args.reduced_motion:
        phases.run("offscreen_and_clipped", lambda: result.update(offscreen_and_clipped(args.exe, profile, args.output)))
        phases.run("other_views", views)
        phases.run("repeated_occurrences", occurrences)
        phases.run("independent_browsers", browsers)
    phases.finish()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--benchmark", action="store_true")
    parser.add_argument("--sustained", action="store_true", help="warm up and measure for 30 seconds each")
    parser.add_argument("--stages", action="store_true")
    parser.add_argument("--reduced-motion", action="store_true")
    parser.add_argument("--phases", help=f"comma-separated subset of {', '.join(PHASES)}; the report is then partial")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.sustained and not args.benchmark:
        parser.error("--sustained requires --benchmark")
    if args.phases and args.benchmark:
        parser.error("--phases selects qualification phases, not a benchmark")
    chosen = selection(args.phases, REDUCED_PHASES if args.reduced_motion else PHASES)
    if "below_viewport" in chosen and "grouped" not in chosen:
        parser.error("below_viewport measures against the grouped phase's geometry: select grouped too")
    if args.worker:
        try:
            exercise(args)
        except BaseException:
            if args.output.exists():
                (args.output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 300)
