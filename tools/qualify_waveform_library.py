"""Exercise optional thumbnails, cache reuse, replacement, and the compact camera on a private desktop."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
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

from capture_interface import control_rects
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import capture, mouse, named_controls, resize
from private_desktop import run
from qualify_spectrum import click_control, kernel, print_window, user32
from qualify_music_browser import register_fixture, browser_states, click, close, launch, panel, right_click, tabs, wait_for
from qualify_waveform import performance_counter, screen_point, wheel
from qualify_waveform_transport import DURATIONS, NativePlayer, fixture, real, wait_for as until

THUMBNAILS = Path("dekzer-analysis.sqlite3")


def recording(path, variant, seconds=2):
    rate = 16000
    with wave.open(str(path), "wb") as out:
        out.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        samples = array("h", (round(23000 * abs(math.sin(variant + 3 * i / rate)) ** 5
                                    * math.sin(0.12 * i)) for i in range(round(rate * seconds))))
        out.writeframes(samples.tobytes())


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
    return dict(mixed=cols, disc=cols, playlist=cols)


def prepare(exe, profile, *scope, product="all"):
    env = dict(os.environ, DEKZER_PROFILE_DIR=str(profile), DEKZER_ANALYSIS_TIMINGS="1")
    def command(*args):
        return subprocess.run([exe.with_name("dekzer-cli.exe"), "analysis", *args], env=env, check=True, capture_output=True, text=True)
    receipt = command("submit", "fixture-" + product + "-" + "-".join(map(str, scope)), product, *map(str, scope))
    request = str(json.loads(receipt.stdout.splitlines()[0])["id"])
    status = json.loads(command("run", request).stdout)
    assert status["total"] == status["fulfilled"] > 0, status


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


def catalog(exe, test_exe, output):
    profile = output / "catalog"
    root, albums = seed(test_exe, profile)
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
    register_fixture(exe, profile, library)
    # This journey paints a grouped catalog. One prepared track per album
    # supplies visible previews without preparing hours of unrelated music.
    with sqlite3.connect(profile / "dekzer-library.sqlite3") as db:
        examples = [row[0] for row in db.execute("""SELECT min(id) FROM tracks
            WHERE root_id IS NOT NULL AND present GROUP BY disc_id ORDER BY min(id)""")]
    prepare(exe, profile, "selection", *examples, product="preview")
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
                assert len(rows(profile / THUMBNAILS)) >= 5
            capture(hwnd, output / f"{name}.png")
        finally:
            close(app)
        if name == "release-cue":
            with stages.open(encoding="utf-8") as trace:
                assert not any(r["stage"].startswith("thumbnail_") for r in csv.DictReader(trace))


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
    with sqlite3.connect(profile / "dekzer-library.sqlite3") as db:
        target, = db.execute("SELECT id FROM tracks WHERE title=?", (title,)).fetchone()
        neighbor, = db.execute("SELECT id FROM tracks WHERE title='First Light'").fetchone()
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Preview Return',0,0)").lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       [(playlist, track, i) for i, track in enumerate([target] + [neighbor] * 35)])
    prepare(exe, profile, "selection", target, neighbor)
    prepared = counts(profile)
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
    assert not player.stage("thumbnail_store", since) or all(r[3] == 0 for r in player.stage("thumbnail_store", since)
                                                                if r[0] <= returned_at)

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
    assert counts(profile) == prepared, "Displaying the playlist changed its preparation workload"
    return dict(dpi=dpi, before=before, held=held, released=released, saved=saved_layout,
                pixels_restored=True, repeated_preview_work=False, restart_restored=True,
                restored_with_source_locked=True, restored_with_column=True)


def exercise_camera(app, hwnd, player, output, report):
    left, width = player.bounds()
    assert width > player.client.right / 4, (left, width)
    x = (left + width * 0.65) / player.client.right
    top, height = player.rows()
    y = (top + height / 2) / player.client.bottom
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
    menu("Full CD")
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
    report["camera"] = dict(zoom=[first, span], pan=panned, follow=followed, full_program_deep=deep)


def counts(profile):
    with sqlite3.connect(profile / "dekzer-analysis.sqlite3") as db:
        jobs, attempts = db.execute("SELECT count(*),coalesce(sum(attempt),0) FROM jobs").fetchone()
        artifacts, = db.execute("SELECT count(*) FROM artifacts").fetchone()
        requests, = db.execute("SELECT count(*) FROM requests").fetchone()
    with sqlite3.connect(profile / "dekzer-library.sqlite3") as db:
        tracks, registered, eligible = db.execute("""SELECT count(*), count(t.root_id),
            count(CASE WHEN t.root_id IS NOT NULL AND s.root_id IS NOT NULL AND t.present THEN 1 END)
            FROM tracks t JOIN files s ON s.id=t.source""").fetchone()
    return dict(jobs=jobs, attempts=attempts, artifacts=artifacts, requests=requests,
                tracks=tracks, registered=registered, eligible=eligible)


def journey(exe, output, test_exe):
    external = output / "External"
    external.mkdir()
    for i in range(60):
        recording(external / f"Piece {i:03}.wav", i, seconds=0.25 if i else 15)
    library = output / "Registered"
    fixture(library, "single")
    changed = library / "Short.wav"
    recording(changed, 0.3)
    register_fixture(exe, output, library)
    settings_path = output / "analysis-settings.json"
    settings_path.write_text(json.dumps({"limits": {"chapter_window": 3}}))
    report = {}
    stages = output / "stages.csv"
    os.environ.update(DEKZER_PRESENTATION_STAGES=str(stages), DEKZER_PLAYBACK_TRACE=str(output / "audio.csv"))
    config = with_column(settings(dict(location=dict(Folder=str(external)), mode="tracks"), {}))
    center = config["layout"]["center"]
    center["children"].append(tabs(panel("queue", 5), panel("browser", 4,
        current=dict(location=dict(Folder=str(library)), mode="tracks"), layouts=thumbnail_layout())))
    center["info"]["stack"]["sizes"] = [190, 620, 620]
    app = launch(exe, output, config)
    try:
        hwnd = wait_for(app)
        report["dpi"] = resize(hwnd, 1440, 900, move=False)
        wait_for(app, "Piece 000")
        wait_for(app, "Waveform not analyzed")
        before = counts(output)
        assert before["eligible"] == before["registered"] == before["tracks"] == 4
        assert before["jobs"] == before["attempts"] == before["artifacts"] == before["requests"] == 0
        for _ in range(8):
            wheel(hwnd, 0.48, 0.54, -360)
        until(lambda: all(r["name"] != "Piece 000" for r in named_controls(hwnd)), "another viewport")
        resize(hwnd, 1240, 620, move=False)
        click(app, "Registered", role="TabItem")
        wait_for(app, "Chapter Alpha")
        for _ in range(8):
            wheel(hwnd, 0.46, 0.54, 360)
        hwnd, point = wait_for(app, "Piece 000")
        click_control(hwnd, point)
        wait_for(app, "Waveform not analyzed")
        assert counts(output) == before
        report["passive"] = before
        click_control(hwnd, point)
        click_control(hwnd, point)
        wait_for(app, "Pause")
        # The external Track keeps the selected waveform presentation.
        # Require a moving cursor for its queue occurrence before pausing.
        player = NativePlayer(hwnd, stages)
        player.scene(False, True, 1, 60, 0, lambda seconds: 0 < seconds < 15, 15)
        assert not any(c["name"] == "Playback position" for c in named_controls(hwnd))
        click(app, "Pause")
        report["external_playback"] = after = counts(output)
        assert all(after[k] == before[k] for k in ("jobs", "attempts", "artifacts", "requests", "registered"))
        assert json.loads(settings_path.read_text()) == {"limits": {"chapter_window": 3}}
        capture(hwnd, output / "external-playback.png")
    finally:
        close(app)

    config = with_column(settings(dict(location=dict(Folder=str(library)), mode="tracks"), {}))
    center = config["layout"]["center"]
    center["children"].append(tabs(panel("analysis", 6)))
    center["info"]["stack"]["sizes"] = [180, 640, 500]
    for phase in ("prepare", "restart", "replacement"):
        windows = {}
        stages = output / f"{phase}-stages.csv"
        os.environ.update(DEKZER_PRESENTATION_STAGES=str(stages), DEKZER_PLAYBACK_TRACE=str(output / f"{phase}-audio.csv"))
        if phase == "replacement":
            recording(changed, 8.7)
            register_fixture(exe, output, library)
        app = launch(exe, output, config)
        try:
            hwnd = wait_for(app)
            resize(hwnd, 1440, 900, move=False)
            wait_for(app, "Chapter Alpha")
            wait_for(app, "Waveform not analyzed" if phase != "restart" else "Waveform ready")
            def analyze(label):
                before = counts(output)
                started = performance_counter()
                click(app, "Analyze Library", role="Button")
                def settled():
                    with sqlite3.connect(output / THUMBNAILS) as db:
                        n, sealed = db.execute("SELECT count(*),sum(sealed) FROM requests").fetchone()
                        missing, = db.execute("""SELECT count(*) FROM members m JOIN requests r ON r.id=m.request
                            LEFT JOIN artifacts a ON a.job=m.job AND a.product=r.product WHERE a.id IS NULL""").fetchone()
                        bound, = db.execute("SELECT count(*) FROM members WHERE request=(SELECT max(id) FROM requests)").fetchone()
                        return n == sealed == before["requests"] + 3 and not missing and bound == before["eligible"]
                deadline = time.monotonic() + 150
                while not settled():
                    if time.monotonic() > deadline:
                        raise AssertionError((label, counts(output)))
                    time.sleep(.05)
                windows[label] = (started, performance_counter())
                after = counts(output)
                report[label] = {k: after[k] - before[k] for k in ("jobs","attempts","artifacts","requests")}
                return report[label]
            change = analyze(phase)
            if phase == "prepare":
                assert change["attempts"] > 0 and change["artifacts"] == before["registered"] * 3, change
                wait_for(app, "Waveform ready")
                assert analyze("repeat") == dict(jobs=0,attempts=0,artifacts=0,requests=3)
                hwnd, point = wait_for(app, "Chapter Alpha")
                click_control(hwnd, point)
                click_control(hwnd, point)
                player = NativePlayer(hwnd, stages)
                until(lambda: player.stage("wave_compact_cursor") or None, "active chapter cursor")
                # Cursor animation can precede the first interactive frame.
                # Wait for the selected chapter and its queue to paint together.
                player.scene(False, True, 1, 4, 0, lambda seconds: 0 < seconds < DURATIONS[0], DURATIONS[0])
                exercise_camera(app, hwnd, player, output, report)
            elif phase == "restart":
                assert change == dict(jobs=0,attempts=0,artifacts=0,requests=3), change
            else:
                assert change == dict(jobs=2,attempts=2,artifacts=3,requests=3), change
        finally:
            close(app)
        with stages.open(encoding="utf-8") as trace:
            measurements = [(int(row["qpc"]), row["stage"], int(row["value"]))
                            for row in csv.DictReader(trace)
                            if row["stage"] in ("analysis_retained_members", "analysis_source_bind")]
        for label, (first, last) in windows.items():
            values = [(stage, value) for tick, stage, value in measurements if first <= tick <= last]
            report[label]["source_binds"] = sum(v for s, v in values if s == "analysis_source_bind")
            report[label]["retained_tracks"] = sum(v for s, v in values if s == "analysis_retained_members")
            if label in ("restart", "repeat"):
                assert report[label]["source_binds"] == 0 and report[label]["retained_tracks"] == before["eligible"], report[label]
    if test_exe:
        catalog(exe, test_exe, output)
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
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 100 if args.playlist_return_only else 420)
