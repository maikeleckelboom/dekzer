"""Exercise optional thumbnails, cache reuse, replacement, and the compact camera on a private desktop."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
import hashlib
import math
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import sys
import time
import traceback
import wave
from array import array
from collections import Counter

from capture_interface import control_rects
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import capture, mouse, named_controls, resize
from private_desktop import run
from qualify_spectrum import click_control, kernel, print_window, user32
from qualify_music_browser import browser_states, click, close, launch, panel, right_click, tabs, wait_for
from qualify_waveform import counter_frequency, performance_counter, screen_point, wheel
from qualify_waveform_transport import NativePlayer, fixture, real, wait_for as until

THUMBNAILS = Path("analysis.sqlite3")


def recording(path, variant, seconds=2):
    rate = 16000
    with wave.open(str(path), "wb") as out:
        out.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        samples = array("h", (round(23000 * abs(math.sin(variant + 3 * i / rate)) ** 5
                                    * math.sin(0.12 * i)) for i in range(round(rate * seconds))))
        out.writeframes(samples.tobytes())


def repeat_recording(source, destination, repeats):
    with wave.open(str(source), "rb") as audio:
        params, samples = audio.getparams(), audio.readframes(audio.getnframes())
    with wave.open(str(destination), "wb") as target:
        target.setparams(params)
        for _ in range(repeats):
            target.writeframesraw(samples)
    return params.nframes * repeats


def rows(database):
    if not database.exists():
        return []
    with sqlite3.connect(database) as db:
        if not db.execute("SELECT 1 FROM sqlite_master WHERE name='artifacts'").fetchone():
            return []
        observations = db.execute("""
            SELECT l.path, json_extract(j.spec, '$.first'), json_extract(j.spec, '$.end'),
                   l.container, length(a.data)
            FROM artifacts a JOIN jobs j ON j.id=a.job JOIN locations l ON l.source=j.source
            WHERE a.product=1 ORDER BY l.path, j.id
        """)
        return [(p.decode("utf-16-le"), first, end, digest, size)
                for p, first, end, digest, size in observations]


def camera(player, since, accepts):
    def changed():
        for row in reversed(player.stage("wave_compact_camera", since)):
            first, span = real(row[3]), real(row[4])
            if accepts(first, span):
                return first, span
    return until(changed, "the requested compact camera")


def thumbnail_layout():
    cols = dict(columns=[dict(field=name, width=width) for name, width in
                         (("Title", 240), ("Waveform", 170), ("Artist", 140), ("Length", 80))])
    return dict(version=3, mixed=cols, disc=cols, playlist=cols)


def enable_preview_preparation(profile):
    (profile / "analysis-settings.json").write_text(json.dumps({"visible_previews": "on_demand"}))


def with_column(config):
    state = config["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
    state["layouts"] = thumbnail_layout()
    # The journeys follow the player's overview waveform.
    config["timeline"] = "waveform"
    return config


def exclusive_audio(path):
    kernel.CreateFileW.argtypes = [W.LPCWSTR, W.DWORD, W.DWORD, W.LPVOID, W.DWORD, W.DWORD, W.HANDLE]
    kernel.CreateFileW.restype = W.HANDLE
    handle = kernel.CreateFileW(str(path), 0x80000000, 0, None, 3, 0x80, None)
    if handle in (None, C.c_void_p(-1).value):
        error = C.windll.kernel32.GetLastError()
        if error in (32, 33):
            return None
        raise C.WinError(error)
    return handle


def scheduler(exe, test_exe, output):
    profile = output / "scheduler"
    profile.mkdir()
    enable_preview_preparation(profile)
    mixes, tracks = profile / "Mixes", profile / "Tracks"
    mixes.mkdir()
    tracks.mkdir()
    short = tracks / "Short recording.wav"
    recording(short, 0.4)
    long_frames = repeat_recording(short, mixes / "Long mix.wav", 450)
    short_frames = long_frames // 450

    config = with_column(settings(dict(location=dict(Folder=str(mixes)), mode="tracks"), {}))
    center = config["layout"]["center"]
    center["children"].append(tabs(panel("queue", 5), panel("browser", 4,
        current=dict(location=dict(Folder=str(tracks)), mode="tracks"), layouts=thumbnail_layout())))
    center["info"]["stack"]["sizes"] = [220, 610, 610]
    stages = profile / "stages.csv"
    (profile / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
    with (profile / "player.log").open("wb") as log:
        app = subprocess.Popen([exe, "--qualify-silent"], stdout=log, stderr=log,
            env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile), DEKZER_PRESENTATION_STAGES=str(stages)))
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1440, 900)
        player = NativePlayer(hwnd, stages)
        started = until(lambda: next((row[0] for row in player.stage("thumbnail_requested")
                                      if row[3] == long_frames), None), "long measurement start")
        click(app, "Tracks", role="TabItem")
        finished = until(lambda: next((row[0] for row in player.stage("thumbnail_ready")
                                       if row[3] == short_frames), None), "independent short waveform")
        assert started < finished, (started, finished)
        assert not any(row[3] == long_frames and row[0] <= finished
                       for row in player.stage("thumbnail_ready"))
        until(lambda: any(os.fsdecode(r[0]).endswith(short.name) for r in rows(profile / THUMBNAILS)),
              "short waveform on disk")
        capture(hwnd, output / "independent-browsers.png")
    finally:
        close(app)

    result = {"dpi": dpi, "short_ready_ms_after_long_start": (finished - started) * 1000 / counter_frequency()}
    for cancel in (False, True):
        name = "canceled-retry" if cancel else "transient-retry"
        profile = output / name
        root, _ = seed(test_exe, profile)
        enable_preview_preparation(profile)
        recording_path = profile / "Presentation Library" / "Opening Notes.wav"
        config = with_column(settings(dict(location=dict(Library=root), mode="tracks", query="Opening Notes"), {}))
        group = config["layout"]["center"]["children"][1]
        group["children"] += (panel("queue", 4),)
        (profile / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
        stages = profile / "stages.csv"
        handle = until(lambda: exclusive_audio(recording_path), "private source lock")
        try:
            with (profile / "player.log").open("wb") as log:
                app = subprocess.Popen([exe, "--qualify-silent"], stdout=log, stderr=log,
                    env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile), DEKZER_PRESENTATION_STAGES=str(stages)))
            try:
                hwnd = wait_for(app)
                resize(hwnd, 1440, 900)
                player = NativePlayer(hwnd, stages)
                retry = until(lambda: player.stage("thumbnail_retry") or None, "retry after a sharing violation")
                if cancel:
                    click(app, "Queue", role="TabItem")
                kernel.CloseHandle(handle)
                handle = None
                if cancel:
                    # The source is readable throughout the would-be retry window.
                    time.sleep(1.5)
                    assert not rows(profile / THUMBNAILS), "hidden browser persisted canceled work"
                    click(app, "Presentation Library", role="TabItem")
                until(lambda: any(os.fsdecode(r[0]).endswith(recording_path.name) for r in rows(profile / THUMBNAILS)),
                      "recovering the preview after a sharing violation")
                wait_for(app, "Waveform ready")
                result[name] = {"scheduled": len(retry), "recovered": True}
            finally:
                close(app)
        finally:
            if handle is not None:
                kernel.CloseHandle(handle)
    return result


def wait_for_chapter_previews(database, minimum):
    """Wait for distinct chapter outputs while their measured frame counters advance."""
    started = changed = time.monotonic()
    previous = None
    with sqlite3.connect(database) as db:
        while True:
            ready, = db.execute("SELECT COUNT(*) FROM artifacts WHERE product=1").fetchone()
            if ready >= minimum:
                return
            work = db.execute("SELECT id,state,attempt,completed FROM jobs ORDER BY id").fetchall()
            progress = (ready, work)
            now = time.monotonic()
            if progress != previous:
                changed, previous = now, progress
            if now - changed > 15 or now - started > 120:
                raise RuntimeError(f"Only {ready}/{minimum} chapter previews ready; work {work}")
            time.sleep(0.1)


def catalog(exe, test_exe, output):
    profile = output / "catalog"
    root, albums = seed(test_exe, profile)
    enable_preview_preparation(profile)
    library = profile / "Presentation Library"
    # Fill the seed's existing mono PCM chunks while keeping tags, chapter
    # boundaries and duration. Only this disposable profile is modified.
    for index, path in enumerate(sorted(library.rglob("*.wav"))):
        with path.open("r+b") as audio:
            audio.seek(12)
            while chunk := audio.read(8):
                tag, length = struct.unpack("<4sI", chunk)
                if tag == b"data":
                    sample = array("h", (round(24000 * math.sin(i / 11)) for i in range(8000)))
                    for section in range(16):
                        amplitude = 0.1 + 0.85 * math.sin(section * 0.44 + index) ** 2
                        pattern = array("h", (round(x * amplitude) for x in sample)).tobytes()
                        frames = (section + 1) * (length // 2) // 16 - section * (length // 2) // 16
                        repeats, rest = divmod(frames * 2, len(pattern))
                        audio.write(pattern * repeats + pattern[:rest])
                    break
                audio.seek(length + length % 2, 1)
    views = scenarios(root, albums, library)
    for name in ("tracks-grouped", "release-cue"):
        current, prefs, label = views[name]
        config = with_column(settings(current, prefs))
        (profile / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
        stages = output / f"{name}-stages.csv"
        env = dict(os.environ, DEKZER_PROFILE_DIR=str(profile), DEKZER_PRESENTATION_STAGES=str(stages))
        with (output / f"{name}.log").open("wb") as log:
            app = subprocess.Popen([exe, "--qualify-silent"], env=env, stdout=log, stderr=log)
        try:
            hwnd = wait_for(app)
            resize(hwnd, 1440, 900)
            wait_for(app, label)
            if name == "tracks-grouped":
                wait_for(app, "Waveform ready", timeout=35)
                wait_for_chapter_previews(profile / THUMBNAILS, 5)
            capture(hwnd, output / f"{name}.png")
        finally:
            close(app)
        if name == "release-cue":
            with stages.open(encoding="utf-8") as trace:
                assert not any(r["stage"].startswith("thumbnail_") for r in csv.DictReader(trace))


def check_restoration(app, hwnd, player, folder, output):
    title = "Piece 001"
    wait_for(app, title)
    wait_for(app, "Waveform ready")
    header, row = control_rects(hwnd, ["Waveform", title])
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise C.WinError()
    x, _, width, _ = header
    _, y, _, height = row
    inset = round(6 * player.dpi)
    box = (x - frame.left + inset, y - frame.top + 2,
           x + width - frame.left - inset, y + height - frame.top - 2)

    def crop():
        return print_window(hwnd).crop(box)

    def has_waveform():
        image = crop()
        return image if sum(count for count, color in image.getcolors(image.width * image.height)
                            if max(color) >= 70) >= image.width else None

    original = until(has_waveform, f"waveform pixels for {title}")
    original.save(output / "preview-before-scroll.png")
    last_build = performance_counter()
    for _ in range(12):
        wheel(hwnd, 0.74, 0.54, -360)
    until(lambda: (names := {r["name"] for r in named_controls(hwnd)})
          and title not in names and any(n.startswith("Piece ") for n in names),
          f"{title} left the virtualized viewport")
    # On return, one earlier row needs new analysis. The target still has
    # its exact committed preview and can be restored while that work runs.
    cold = output / "cold-neighbor.wav"
    cold_frames = repeat_recording(output / "pattern-0.wav", cold, 450)
    cold.replace(folder / "Piece 000.wav")
    returned = performance_counter()
    for _ in range(12):
        wheel(hwnd, 0.74, 0.54, 360)
    wait_for(app, title)
    assert control_rects(hwnd, [title])[0] == row, "Returned row is displaced"
    try:
        until(lambda: crop().tobytes() == original.tobytes(), f"restored waveform pixels for {title}")
    finally:
        crop().save(output / "preview-after-scroll.png")
    warm_frames = 40_000
    cached = next(row[0] for row in player.stage("thumbnail_cached", returned) if row[3] == warm_frames)
    cold_ready = [row[0] for row in player.stage("thumbnail_ready", returned) if row[3] == cold_frames]
    assert not cold_ready or cached < cold_ready[0], "A cold neighbor blocked the persisted preview"
    until(lambda: any(row[3] == cold_frames for row in player.stage("thumbnail_requested", returned)),
          "cold neighbor admitted after persisted previews")
    requests = player.stage("thumbnail_requested", last_build)
    assert all(row[3] == cold_frames for row in requests), "The warm viewport started reanalysis"
    return dict(pixels_restored=True, reanalysis_of_returning_row=False)


def painted_waveform(hwnd, title):
    controls = named_controls(hwnd)
    row = next((control for control in controls if control["name"] == title), None)
    if row is None:
        return None
    cell = next((control for control in controls
                 if control["name"] == "Waveform ready" and control["y"] == row["y"]), None)
    if cell is None:
        return None
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise C.WinError()
    x, y = cell["x"] - frame.left, cell["y"] - frame.top
    pixels = print_window(hwnd).crop((x + 12, y + 3, x + cell["width"] - 12, y + cell["height"] - 3))
    colored = sum(count for count, color in pixels.getcolors(pixels.width * pixels.height)
                  if max(color) >= 70 and max(color) - min(color) >= 12)
    return (cell, pixels) if colored >= pixels.width else None


def playlist_return(exe, test_exe, output):
    profile = output / "playlist"
    title = "Opening Notes"
    opening = output / "playlist-recording.wav"
    recording(opening, 3.2, seconds=2.5)
    seed(test_exe, profile, opening)
    enable_preview_preparation(profile)
    with sqlite3.connect(profile / "library.sqlite3") as db:
        target, = db.execute("SELECT id FROM tracks WHERE title=?", (title,)).fetchone()
        neighbor, = db.execute("SELECT id FROM tracks WHERE title='First Light'").fetchone()
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Preview Return',0,0)").lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(playlist, track, i) for i, track in enumerate([target] + [neighbor] * 35)])
    columns = [dict(field=field, width=width, pin=pin) for field, width, pin in (
        ("Cover", 40, "Left"), ("Title", 146, "None"), ("Artist", 72, "None"),
        ("Waveform", 240, "None"), ("Album", 72, "None"), ("Length", 60, "None"),
        ("Format", 64, "None"), ("Year", 64, "None"), ("Plays", 72, "None"),
        ("LastPlayed", 100, "None"), ("Favorite", 36, "Right"))]
    hidden = [dict(field="Rating", width=100, pin="None")]
    config = with_column(settings(dict(location=dict(Playlist=playlist), mode="tracks"), {}))
    config["table_layouts"] = thumbnail_layout()
    browser = config["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
    browser["layouts"]["playlist"] = dict(columns=columns, hidden=hidden, adaptive=False)
    stages = output / "playlist-stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, profile, config)
    hwnd = None
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1060, 760, move=False)
        d = dpi / 96
        player = NativePlayer(hwnd, stages)

        def headers():
            controls = named_controls(hwnd)
            artist = next((c for c in controls if c["name"] == "Artist" and c["kind"] == "DataItem"), None)
            return {c["name"]: c for c in controls if artist and c["y"] == artist["y"] and c["kind"] == "DataItem"}

        def column_geometry(items):
            left = min(cell["x"] for cell in items.values())
            return {name: (cell["x"] - left, cell["width"]) for name, cell in items.items()}

        def preview():
            return painted_waveform(hwnd, title)

        wait_for(app, title)
        until(preview, "the first playlist waveform")
        before = headers()
        artist = before["Artist"]
        assert before["Waveform"]["width"] == round(240 * d), before
        grip = W.POINT(artist["x"] + artist["width"] - 3, artist["y"] + artist["height"] // 2)
        mouse(hwnd, 0x200, grip, 0)
        mouse(hwnd, 0x201, grip, 1)
        for offset in (12, 24, 48):
            mouse(hwnd, 0x200, W.POINT(grip.x + round(offset * d), grip.y), 1)
            time.sleep(0.06)
        held = until(lambda: (h := headers()) and h["Artist"]["width"] - artist["width"] == round(48 * d) and h,
                     "held Artist width")
        # A release at a position newer than the last drag move must count.
        mouse(hwnd, 0x202, W.POINT(grip.x + round(64 * d), grip.y), 0)
        released = until(lambda: (h := headers()) and h["Artist"]["width"] - artist["width"] == round(64 * d) and h,
                         "released Artist width")
        cell, pixels = until(preview, "aligned playlist waveform after release")
        assert (cell["x"], cell["width"]) == (released["Waveform"]["x"], released["Waveform"]["width"])
        pixels.save(output / "playlist-before-scroll.png")
        since = performance_counter()
        for _ in range(8):
            wheel(hwnd, 0.65, 0.56, -360)
        until(lambda: (names := {c["name"] for c in named_controls(hwnd)}) and title not in names
              and "First Light" in names, "first playlist row left the viewport")
        for _ in range(8):
            wheel(hwnd, 0.65, 0.56, 360)
        _, returned = until(preview, "playlist waveform after scrolling back")
        returned.save(output / "playlist-after-scroll.png")
        assert pixels.tobytes() == returned.tobytes(), "Returning playlist waveform pixels changed"
        returned_at = performance_counter()

        resize(hwnd, 1600, 760, move=False)
        until(lambda: headers()["Artist"]["width"] > released["Artist"]["width"], "wider pane shares spare room")
        resize(hwnd, 1060, 760, move=False)
        saved_geometry = column_geometry(released)
        until(lambda: (cells := headers()) and column_geometry(cells) == saved_geometry,
              "narrow pane restores divider positions")
        locked = until(lambda: exclusive_audio(profile / "Presentation Library" / f"{title}.wav"),
                       "private lock on the analyzed track")
        try:
            click(app, "Evening Session")
            wait_for(app, "Evening Session", role="TabItem")
            click(app, "Preview Return", role="Button")
            wait_for(app, title)
            assert column_geometry(headers()) == saved_geometry, "Navigation changed the saved column geometry"
            _, navigated = until(preview, "playlist waveform without source access")
            assert pixels.tobytes() == navigated.tobytes()
        finally:
            kernel.CloseHandle(locked)
    except BaseException:
        if hwnd:
            (output / "playlist-controls.json").write_text(json.dumps(named_controls(hwnd), indent=2), encoding="utf-8")
            capture(hwnd, output / "playlist-failure.png")
        raise
    finally:
        close(app)
    assert not any(row[3] == 40_000 and row[0] <= returned_at
                   for event in ("thumbnail_cached", "thumbnail_requested")
                   for row in player.stage(event, since)), "Nearby return repeated preview work"

    saved_layout = browser_states(profile / "workspace-v1.json")[1]["layouts"]["playlist"]
    assert saved_layout["hidden"] == hidden
    assert [(c["field"], c["pin"]) for c in saved_layout["columns"]] == [(c["field"], c["pin"]) for c in columns]
    app = launch(exe, profile)
    hwnd = None
    try:
        hwnd = wait_for(app)
        resize(hwnd, 1060, 760, move=False)
        wait_for(app, title)
        until(lambda: (cells := headers()) and column_geometry(cells) == saved_geometry, "restarted playlist geometry")
        until(preview, "restarted playlist waveform pixels")
        resize(hwnd, 1600, 760)
        def toggle_waveform():
            header = headers()["Title"]
            right_click(hwnd, W.POINT(header["x"] + header["width"] // 2, header["y"] + header["height"] // 2))
            click(app, "Waveform", role="MenuItem")
        toggle_waveform()
        until(lambda: "Waveform" not in headers(), "hidden waveform column")
        toggle_waveform()
        until(preview, "painted waveform after restoring the column")
    except BaseException:
        if hwnd:
            (output / "playlist-restart-controls.json").write_text(json.dumps(named_controls(hwnd), indent=2), encoding="utf-8")
            capture(hwnd, output / "playlist-restart-failure.png")
        raise
    finally:
        close(app)
    return dict(dpi=dpi, before=before, held=held, released=released, saved=saved_layout,
                pixels_restored=True, repeated_preview_work=False, restart_restored=True,
                restored_with_source_locked=True, restored_with_column=True)


def journey(exe, output, test_exe):
    folder = output / "Recordings"
    cue, _ = fixture(folder, "single")
    patterns = [output / f"pattern-{i}.wav" for i in range(6)]
    for variant, path in enumerate(patterns):
        recording(path, variant * 0.4)
    for index in range(256):
        path = folder / f"Piece {index:03}.wav"
        if index == 1:
            recording(path, 3.2, seconds=2.5)
        else:
            os.link(patterns[index % len(patterns)], path)
    database = output / THUMBNAILS
    report = {}
    for phase in ("passive", "held", "cold", "warm", "replacement"):
        config = with_column(settings(dict(location=dict(Folder=str(folder)), mode="tracks"), {}))
        if phase in ("passive", "held"):
            browser = config["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
            browser["layouts"]["mixed"]["columns"].insert(2, dict(field="Analysis", width=140))
            if phase == "held":
                browser["current"]["query"] = "Piece 0"
                (output / "analysis-settings.json").write_text(json.dumps({
                    "visible_previews": "on_demand", "limits": {"free_space_reserve_bytes": 2**64 - 1}
                }))
        elif phase == "cold":
            enable_preview_preparation(output)
        (output / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
        stages = output / f"{phase}-stages.csv"
        env = dict(os.environ, DEKZER_PROFILE_DIR=str(output), DEKZER_PRESENTATION_STAGES=str(stages),
                   DEKZER_PLAYBACK_TRACE=str(output / f"{phase}-audio.csv"))
        if phase == "replacement":
            replaced = folder / "Piece 000.wav"
            temp = output / "changed.wav"
            recording(temp, 17.5)
            temp.replace(replaced)
        command = [exe, "--qualify-silent"]
        with (output / f"{phase}.log").open("wb") as log:
            app = subprocess.Popen(command, env=env, stdout=log, stderr=log)
        hwnd = None
        try:
            hwnd = wait_for(app)
            resize(hwnd, 1440, 480 if phase == "held" else 900, move=False)
            if phase == "passive":
                wait_for(app, "Piece 001")
                wait_for(app, "No waveform preview", role="DataItem")
                wait_for(app, "Waveform not analyzed", role="DataItem")
                for _ in range(8):
                    wheel(hwnd, 0.74, 0.54, -360)
                until(lambda: all(r["name"] != "Piece 001" for r in named_controls(hwnd)),
                      "a second viewport of unprepared files")
                wait_for(app, "Waveform not analyzed")
                with sqlite3.connect(database) as db:
                    for table in ("jobs", "requests", "artifacts"):
                        assert db.execute(f"SELECT count(*) FROM {table}").fetchone() == (0,)
                with sqlite3.connect(output / "library.sqlite3") as db:
                    assert db.execute("SELECT count(*) FROM tracks").fetchone() == (0,)
                report["passive"] = dict(registered=0, jobs=0, requests=0, artifacts=0)
                continue
            if phase == "held":
                def stop_buttons():
                    return [c["name"] for c in named_controls(hwnd)
                            if c["kind"] == "Button" and c["name"].startswith("Stop preparing waveform preview")]

                def visible_files():
                    return {c["name"] for c in named_controls(hwnd) if c["name"].startswith("Piece ")}

                target = until(lambda: next(iter(stop_buttons()), None), "an active loose-file preview")
                before = visible_files()
                _, point = wait_for(app, target, role="Button")
                # Hold the asynchronous lease deletion while a resize replaces
                # the visible worker. The stopped row stays in both viewports.
                with sqlite3.connect(database) as blocker:
                    blocker.execute("BEGIN IMMEDIATE")
                    click_control(hwnd, point)
                    resize(hwnd, 1440, 900, move=False)
                    until(lambda: len(visible_files() - before) >= 3, "new visible preview demand")
                    blocker.rollback()
                wait_for(app, "Waveform preview stopped", role="DataItem")
                until(lambda: any(label != target for label in stop_buttons()), "neighbor preview remains active")
                assert target not in stop_buttons()
                report["stop_across_viewports"] = target
                assert not rows(database)
                with sqlite3.connect(output / "library.sqlite3") as db:
                    assert db.execute("SELECT count(*) FROM tracks").fetchone() == (0,)
                report["stop_unregistered"] = True
                continue
            until(lambda: len(rows(database)) >= 5, "five persisted visible thumbnails")
            player = NativePlayer(hwnd, stages)
            if phase == "replacement":
                digest = hashlib.sha256(replaced.read_bytes()).digest()
                until(lambda: any(Path(row[0]) == replaced and row[3] == digest for row in rows(database)),
                      "a committed waveform for the replacement")
                _, pixels = until(lambda: painted_waveform(hwnd, "Piece 000"), "replacement waveform pixels")
                pixels.save(output / "replacement-waveform.png")
            else:
                event = "thumbnail_cached" if phase == "warm" else "thumbnail_ready"
                until(lambda: player.stage(event) or None, event)
            wait_for(app, "Waveform ready")
            if phase == "warm":
                assert not player.stage("thumbnail_ready")
                report["viewport_return"] = check_restoration(app, hwnd, player, folder, output)
            capture(hwnd, output / f"{phase}.png")
            if phase == "cold":
                wait_for(app, "Chapter Alpha")
                point = player.control("Chapter Alpha")
                click_control(hwnd, point)
                click_control(hwnd, point)
                until(lambda: player.stage("wave_compact_cursor") or None, "active chapter cursor")

                left, width = player.bounds()
                assert width > player.client.right / 4, (left, width)
                x = (left + width * 0.65) / player.client.right
                y = 1 - 29 * player.dpi / player.client.bottom
                location = (int(y * player.client.bottom) << 16) | int(x * player.client.right)
                user32.SendMessageW(hwnd, 0x200, 0, location)
                start = performance_counter()
                wheel(hwnd, x, y, 120)
                first, span = camera(player, start, lambda _, span: 0 < span < 1)
                # Zooming from Fit follows playback. Panning enters inspection,
                # where a subsequent zoom holds the pointer's source time.
                start = performance_counter()
                wheel(hwnd, x, y, 120, horizontal=True)
                panned = camera(player, start, lambda origin, s: abs(origin - first) > 0.001 and abs(s - span) < 1e-6)
                start = performance_counter()
                wheel(hwnd, x, y, 120)
                old_origin, old_span = panned
                panned = camera(player, start, lambda _, s: 0 < s < old_span)
                assert abs(panned[0] + panned[1] * 0.65 - old_origin - old_span * 0.65) < 0.01
                span = panned[1]
                capture(hwnd, output / "inspection.png")
                def menu(label):
                    right_click(hwnd, screen_point(hwnd, x, y))
                    player.click(label)

                start = performance_counter()
                menu("Follow Playback")
                followed = camera(player, start, lambda origin, s: abs(origin - panned[0]) > 0.001 and abs(s - span) < 1e-6)
                start = performance_counter()
                menu("Fit Overview")
                camera(player, start, lambda origin, s: origin == 0 and s == 1)
                player.click("Full CD scope")
                until(lambda: player.stage("wave_compact_disc") or None, "full CD strip")
                player.click("Pause")
                start = performance_counter()
                user32.SendMessageW(hwnd, 0x200, 0, location)
                for _ in range(32):
                    wheel(hwnd, x, y, 120)
                deep = camera(player, start, lambda _, s: 0 < s <= 33 / (60 * 48000))
                until(lambda: any(row[3] > 0 for row in player.stage("wave_residency_pcm", start)),
                      "decoded PCM in the CUE chapter under inspection")
                capture(hwnd, output / "chapter-trace.png")
                # The slider always spans the full scope, even when the
                # optional overview has been magnified to just a few frames.
                menu("Show Overview Waveform")
                slider, = control_rects(hwnd, ["Playback position"])
                sx, sy, sw, sh = slider
                point = W.POINT(round(sx + sw / 2), round(sy + sh / 2))
                click_control(hwnd, point)
                until(lambda: any(r["name"].startswith("Elapsed 0:30") or r["name"].startswith("Elapsed 0:29")
                                  for r in named_controls(hwnd)), "slider seek in the full program")
                right_click(hwnd, point)
                start = performance_counter()
                player.click("Show Overview Waveform")
                restored = camera(player, start, lambda _, s: abs(s - deep[1]) < 1e-8)
                report["overview_after_slider"] = restored
                menu("Fit Overview")
                report["camera"] = dict(zoom=[first, span], pan=panned, follow=followed, full_cd_deep=deep)
            observed = rows(database)
            report[phase] = dict(records=len(observed), largest_record=max(r[4] for r in observed),
                                 events=dict(Counter(r[2] for r in player.records() if r[2].startswith("thumbnail_"))))
            assert len(observed) < 100 and report[phase]["largest_record"] <= 38 * 1024, report
            if phase == "warm":
                assert report[phase]["events"].get("thumbnail_cached", 0) > 0
        except BaseException:
            if hwnd:
                capture(hwnd, output / f"{phase}-failure.png")
            raise
        finally:
            close(app)
        with (output / f"{phase}-audio.csv").open(encoding="utf-8", newline="") as file:
            audio = [r for r in csv.DictReader(file) if all(r.values())]
        assert all(int(row[key]) == 0 for row in audio for key in ("device_errors", "decode_errors", "wave_gpu_errors"))
    if test_exe:
        catalog(exe, test_exe, output)
        report["catalog_captures"] = ["tracks-grouped", "release-cue"]
        report["scheduler"] = scheduler(exe, test_exe, output)
        report["playlist_return"] = playlist_return(exe, test_exe, output)
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--test-exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--playlist-return-only", action="store_true", help="Run only the playlist resize and preview journey")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.playlist_return_only and not args.test_exe:
        parser.error("--playlist-return-only requires --test-exe")
    if args.worker:
        try:
            if args.playlist_return_only:
                report = playlist_return(args.exe, args.test_exe, args.output)
                (args.output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
            else:
                journey(args.exe, args.output, args.test_exe)
        except BaseException:
            (args.output / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 100 if args.playlist_return_only else 300)
