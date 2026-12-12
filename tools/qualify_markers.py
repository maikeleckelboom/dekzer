"""Exercise saved cue points in a silent native player with a disposable mixed-rate CD."""
import argparse
from contextlib import closing
from ctypes import wintypes as W
import json
import math
import os
from pathlib import Path
import sqlite3
import sys
import time
import traceback

from PIL import Image
from capture_reference_workspaces import RATE, mouse, write_mix
from capture_interface import accessibility, control_rects, held_modifier, modified_key, press
from qualify_music_browser import register_fixture
from private_desktop import run, verify_worker
from qualify_music_browser import click, close, launch, wait_for
from qualify_spectrum import click_control, screenshot, user32
from qualify_waveform import performance_counter, settings, wheel
from qualify_waveform_transport import NativePlayer, fixture, real, wait_for as until
from qualify_workspace_dock import center, drag, layout_shape, tab, visible_tabs


def saved_rows(db_path):
    with closing(sqlite3.connect(db_path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        return db.execute("SELECT id,name,color,frame,revision FROM musical_markers ORDER BY id").fetchall()


def add_at_pointer(app, native, x):
    y = native.client.bottom - round(14 * native.dpi)
    position = (y << 16) | x
    user32.SendMessageW(native.hwnd, 0x200, 0, position)
    user32.SendMessageW(native.hwnd, 0x204, 2, position)
    user32.SendMessageW(native.hwnd, 0x205, 0, position)
    click(app, "Add Cue Point Here", role="MenuItem")


def journey(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    cue, rates = fixture(output / "music", "multiple")
    register_fixture(exe, output, cue.parent)
    config = settings(cue, 1)
    config.update(show_full_program=False, collection=dict(mode="tracks", subfolders=[]))
    stages = output / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, output, config)
    db_path = output / "dekzer-library.sqlite3"

    def rows():
        return saved_rows(db_path)

    def menu(label):
        click(app, "Now Playing actions")
        click(app, label, role="MenuItem")

    def replace_text(name, text):
        click(app, name)
        modified_key(hwnd, 0x11, ord("A"))
        for letter in text:
            user32.SendMessageW(hwnd, 0x0102, ord(letter), 1)

    def count_columns(path, color):
        # Restrict to the detail deck above the player. A marker crosses the entire lane.
        with Image.open(path) as image:
            image = image.convert("RGB")
            return [x for x in range(image.width // 3, image.width)
                    if all(image.getpixel((x, int(image.height * f))) == color for f in (0.32, 0.42, 0.52))]

    def deck_menu(label):
        x, y = round(native.client.right * 0.7), round(native.client.bottom * 0.4)
        position = (y << 16) | x
        user32.SendMessageW(hwnd, 0x200, 0, position)
        user32.SendMessageW(hwnd, 0x204, 2, position)
        user32.SendMessageW(hwnd, 0x205, 0, position)
        click(app, label, role="MenuItem")

    def marker_rows(name):
        path = output / (name + ".png")
        screenshot(hwnd, path)
        with Image.open(path) as image:
            image = image.convert("RGB")
            return [y for y in range(image.height // 6, image.height * 4 // 5)
                    if all(image.getpixel((int(image.width * f), y)) == color for f in (0.55, 0.7, 0.82))]

    hwnd = None
    try:
        hwnd, point = wait_for(app, "Chapter Alpha")
        click_control(hwnd, point)
        click_control(hwnd, point)
        click(app, "Pause")
        wait_for(app, "Play")
        native = NativePlayer(hwnd, stages)
        menu("Show Cue Points")
        wait_for(app, "Track · 0 cues")
        # The empty panel offers an add pad where the first cue will appear.
        click(app, "Add cue at playhead", role="Button")
        first = until(lambda: rows() or None, "a persistent playhead cue point")[0]
        native.select_scope("Full CD")
        left, width = native.bounds()
        # Another source file, with its own frame zero and a different rate.
        x = round(left + width * 24 / 60)
        add_at_pointer(app, native, x)
        second = until(lambda: (r := rows()) and len(r) == 2 and r[1], "the explicit CD position")
        expected = math.floor(((x - left) / width * 60 - 18) * rates[1] + 1e-6)
        assert abs(second[3] - expected) <= 1, (second, expected)
        since = performance_counter()
        menu("Next Cue Point")
        native.scene(True, False, 2, 3, since,
                     lambda t: abs((t - 18) * rates[1] - second[3]) < 2, 60)
        wait_for(app, "Play")

        # Track scope singles out the second chapter for keyboard and editor
        # actions. F2 opens the focused pad's editor.
        native.select_scope("Track")
        wait_for(app, "Track · 1 cue")
        hwnd, _ = wait_for(app, "Play Cue 1")
        control_rects(hwnd, ["Play Cue 1"], focus=True)
        press(hwnd, 0x71)
        wait_for(app, "Cue point name")
        replace_text("Cue point name", "Break")
        click(app, "Expand source frame")
        replace_text("Source frame", str(second[3] + 150))
        click(app, "Rose cue color")
        screenshot(hwnd, output / "editor.webp", attempts=3)
        click(app, "Save")
        saved = until(lambda: (r := rows()) and r[1][1] == "Break" and r[1], "the edited cue point")
        assert saved == (second[0], "Break", 0xE159AA, second[3] + 150, second[4] + 1), saved
        wait_for(app, "Play Break")
        native.select_scope("Full CD")
        wait_for(app, "Full CD · 2 cues")
        wait_for(app, "Play Cue 1")
        screenshot(hwnd, output / "full-cd.webp", attempts=3)
        native.select_scope("Track")
        wait_for(app, "Track · 1 cue")
        # A clean reopen restores the docked panel and the edited point.
        close(app)
        stages = output / "reopened-stages.csv"
        os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
        app = launch(exe, output)
        hwnd, _ = wait_for(app, "Now Playing actions")
        native = NativePlayer(hwnd, stages)
        wait_for(app, "Play Break")
        # Hide Cue Points to return to the original workspace.
        hwnd, tab = wait_for(app, "Cue Points", role="TabItem")
        mouse(hwnd, 0x204, tab, 2)
        mouse(hwnd, 0x205, tab, 0)
        click(app, "Hide Cue Points", role="MenuItem")
        # Resume, then jump back to the marker while the clock advances.
        click(app, "Play")
        wait_for(app, "Pause")
        click(app, "Now Playing actions")
        hwnd, previous = wait_for(app, "Previous Cue Point", role="MenuItem")
        since = performance_counter()
        click_control(hwnd, previous)
        # A visible moving mark is presented through a scene paint.
        until(lambda: any(saved[3] <= real(r[3]) < saved[3] + rates[1] / 4
                          for r in native.stage("wave_scene_playhead", since)), "the playing marker seek")
        wait_for(app, "Pause")
        screenshot(hwnd, output / "follow-a.png")
        time.sleep(0.35)
        screenshot(hwnd, output / "follow-b.png")
        color = (0xE1, 0x59, 0xAA)
        a = count_columns(output / "follow-a.png", color)
        b = count_columns(output / "follow-b.png", color)
        assert a and b and max(b) < min(a), (a, b)
        click(app, "Pause")
        wait_for(app, "Play")
        # Put the cue a second before the paused playhead. Both orientations
        # must project that same frame on opposite sides of the time axis.
        left, width = native.bounds()
        native.click_x(round(left + width * 7 / 12))
        deck_menu("Vertical Time Axis")
        down = until(lambda: marker_rows("down") or None, "a vertical-axis cue point")
        deck_menu("Reverse Time Axis")
        up = until(lambda: r if (r := marker_rows("up")) and min(r) > max(down) else None,
                   "the reversed vertical cue point")
        wheel(hwnd, 0.7, 0.4, 120, horizontal=True)
        wait_for(app, "Follow playback")
        inspecting = until(lambda: r if (r := marker_rows("inspection")) and r != up else None,
                           "the cue point in the independent inspection viewport")
    except Exception:
        if hwnd:
            screenshot(hwnd, output / "failure.png")
        raise
    finally:
        close(app)
    stages = output / "navigation-stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, output)
    try:
        hwnd, _ = wait_for(app, "Now Playing actions")
        restored = NativePlayer(hwnd, stages)
        menu("Show Cue Points")
        hwnd, pad = wait_for(app, "Play Break")
        control_rects(hwnd, ["Play Break"], focus=True)
        since = performance_counter()
        press(hwnd, 0x20)
        restored.scene(False, False, 2, 3, since,
                       lambda t: abs(t * rates[1] - saved[3]) < 2, 12)
        wait_for(app, "Play")
        # A pad's menu removes the cue without opening the editor.
        mouse(hwnd, 0x204, pad, 2)
        mouse(hwnd, 0x205, pad, 0)
        click(app, "Remove Cue Point", role="MenuItem")
        until(lambda: len(rows()) == 1, "removal after restart")
    finally:
        close(app)
    report = dict(desktop=desktop, dpi=round(native.dpi * 96), playhead_frame=first[3],
                  selected_frame=second[3], expected_frame=expected, moved_frame=saved[3],
                  marker_color=saved[2], paused_seek=True, playing_seek=True, reopened=True,
                  following_marker_columns=[a, b], vertical_marker_rows=[down, up, inspecting])
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


def standalone(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    source = output / "music" / "Night Session.wav"
    source.parent.mkdir()
    duration = 40
    write_mix(source, duration)
    register_fixture(exe, output, source.parent)
    config = settings(source, 1)
    stages = output / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, output, config, source=source)
    db = output / "dekzer-library.sqlite3"
    hwnd = None
    try:
        hwnd, _ = wait_for(app, "Now Playing actions")
        native = NativePlayer(hwnd, stages)
        click(app, "Pause")
        wait_for(app, "Play")
        click(app, "Now Playing actions")
        click(app, "Show Cue Points", role="MenuItem")
        wait_for(app, "Track · 0 cues")
        # The chronological list holds the editing and ordering checks. The
        # choice persists with the panel across the reopen below.
        click(app, "Show cue list")
        left, width = native.bounds()
        for index, fraction in enumerate((0.80, 0.20, 0.40), 1):
            x = round(left + fraction * width)
            if index < 3:
                add_at_pointer(app, native, x)
            else:
                # Alt-click marks the pointer's position without a seek.
                before = native.stage("wave_deck_position")[-1][3]
                y = native.client.bottom - round(14 * native.dpi)
                with held_modifier(hwnd, 0x12):
                    for message, buttons in ((0x200, 0), (0x201, 1), (0x202, 0)):
                        user32.PostMessageW(hwnd, message, buttons, (y << 16) | x)
            wait_for(app, f"Go to Cue {index}")
            if index == 3:
                alt = max(saved_rows(db), key=lambda r: r[0])[3]
                assert abs(alt - math.floor((x - left) / width * duration * RATE)) <= 1, alt
                time.sleep(0.3)
                assert native.stage("wave_deck_position")[-1][3] == before, "Alt-click moved the playhead"
            if index == 1:
                created = saved_rows(db)[0][3]
                activated = performance_counter()
                click(app, "Go to Cue 1")
                until(lambda: any(r[4] == created for r in native.stage("cue_execute", activated)),
                      "the newly created cue to execute on the paused mixer")
        # Cues created after, before and between take their numbers, and their
        # automatic names, from their positions in time.
        labels = ["Go to Cue 1", "Go to Cue 2", "Go to Cue 3"]
        bounds = control_rects(hwnd, labels)
        assert bounds[0][1] < bounds[1][1] < bounds[2][1], bounds
        rows = saved_rows(db)
        assert len({r[2] for r in rows}) == 3
        states = accessibility(hwnd, labels)
        assert all(states[n]["focusable"] and states[n]["role"] == "ControlType.Button" for n in labels)
        for label, name in zip(labels, ["Kick enters", "Bass enters", "Breakdown"], strict=True):
            click(app, label.replace("Go to", "Edit"))
            wait_for(app, "Cue point name")
            for letter in name:
                user32.SendMessageW(hwnd, 0x0102, ord(letter), 1)
            press(hwnd, 0x0D)
            wait_for(app, f"Go to {name}")
        click(app, "Go to Bass enters")
        wait_for(app, "Play")
        screenshot(hwnd, output / "standalone.webp", attempts=3)
        # Reposition the earliest cue past the other two. Check its source frame and order.
        click(app, "Edit Kick enters")
        since = performance_counter()
        native.click_x(round(left + width * 0.90))
        _, elapsed = native.scene(False, False, 1, 1, since, lambda t: 35 < t < 37, duration)
        expected = round(elapsed * RATE)
        click(app, "Use playhead")
        click(app, "Save")
        moved = until(lambda: (r := saved_rows(db))[1][3] == expected and r[1], "the sampled playhead frame")
        assert moved[0] == rows[1][0]
        wait_for(app, "Go to Kick enters")
        control_rects(hwnd, ["Go to Kick enters"], focus=True)
        modified_key(hwnd, 0x11, ord("Z"))
        until(lambda: saved_rows(db)[1][3] == rows[1][3], "undo restoring the cue frame")
        def kick_before_bass():
            kick, bass = control_rects(hwnd, ["Go to Kick enters", "Go to Bass enters"])
            return kick[1] < bass[1]
        until(kick_before_bass, "the cue list to publish the reversed move")
        click(app, "Dekzer menu")
        click(app, "Redo Move Cue Point", role="MenuItem")
        moved = until(lambda: (r := saved_rows(db)[1])[:4] == moved[:4] and r[4] > moved[4] and r, "redo restoring the moved cue by ID")
        activated = performance_counter()
        click(app, "Go to Kick enters")
        until(lambda: any(r[4] == expected for r in native.stage("cue_execute", activated)),
              "the moved cue to execute on the paused mixer")
        assert not native.stage("cue_pcm", activated), "moving a paused cue started playback"
        bounds = control_rects(hwnd, ["Go to Kick enters", "Go to Bass enters", "Go to Breakdown"])
        assert bounds[1][1] < bounds[2][1] < bounds[0][1], bounds
        # Cancel returns keyboard focus to the cue that opened the editor.
        click(app, "Edit Kick enters")
        wait_for(app, "Track time")
        press(hwnd, 0x1B)
        wait_for(app, "Edit Kick enters")
        press(hwnd, 0x0D)
        wait_for(app, "Cue point name")
        press(hwnd, 0x1B)
        wait_for(app, "Edit Kick enters")

        # Pads page through banks of eight in time order. Six more cues fill
        # bank A and push the latest, Kick enters, to bank B.
        click(app, "Show cue pads")
        y = native.client.bottom - round(14 * native.dpi)
        for count, fraction in enumerate((0.05, 0.15, 0.25, 0.5, 0.6, 0.7), 4):
            x = round(left + fraction * width)
            with held_modifier(hwnd, 0x12):
                for message, buttons in ((0x200, 0), (0x201, 1), (0x202, 0)):
                    user32.PostMessageW(hwnd, message, buttons, (y << 16) | x)
            wait_for(app, f"Track · {count} cues")
        wait_for(app, "Bank A of 2")
        assert not accessibility(hwnd, ["Play Kick enters"]), "bank A shows a ninth cue"
        click(app, "Next cue bank")
        wait_for(app, "Bank B of 2")
        wait_for(app, "Play Kick enters")
        # An empty pad on bank B adds a cue at an early playhead. The cue lands
        # first in time, and its bank comes into view.
        native.click_x(round(left + width * 0.02))
        click(app, "Add cue at playhead")
        added = until(lambda: (r := saved_rows(db)) and len(r) == 10 and r[-1], "the empty pad's cue")
        wait_for(app, "Bank A of 2")
        assert added[3] < min(r[3] for r in saved_rows(db)[:-1]), added
        # Its automatic name follows its number, whatever the count when it was made.
        wait_for(app, "Play Cue 1")
        click(app, "Show cue list")
        wait_for(app, "Go to Kick enters")

        def camera():
            row = native.stage("wave_compact_camera")[-1]
            return real(row[3]), real(row[4])

        for _ in range(5):
            wheel(hwnd, 0.65, 0.98, 120)
        until(lambda: camera()[1] < 0.5, "a zoomed compact overview")
        since = performance_counter()
        click(app, "Go to Bass enters")
        frame = rows[2][3]
        native.scene(False, False, 1, 1, since, lambda t: abs(t * RATE - frame) < 2, duration)
        first, span = camera()
        assert abs(first + span / 2 - frame / RATE / duration) < 0.0001

        # Inspect without changing the saved frame, then resume by keyboard.
        wheel(hwnd, 0.65, 0.98, 120, horizontal=True)
        wait_for(app, "Follow playback in overview")
        inspected, held_span = camera()
        assert inspected != first and held_span == span
        control_rects(hwnd, ["Follow playback in overview"], focus=True)
        press(hwnd, 0x20)
        until(lambda: abs(camera()[0] - first) < 0.0001, "Follow to restore the viewport")
        wait_for(app, "Play")
        tabs = visible_tabs(hwnd)
        deck = tab(tabs, "Waveform")
        drag(hwnd, tab(tabs, "Cue Points"), W.POINT(deck[1] + deck[3] + 8, center(deck).y))
        wait_for(app, "Go to Kick enters")
    except Exception:
        if hwnd:
            screenshot(hwnd, output / "failure.png")
        raise
    finally:
        close(app)

    def joined(node):
        if node[0] == "tabs":
            return [child[0] for child in node[2]] == ["dekzer.waveform", "dekzer.cue-points"]
        return node[0] == "split" and any(joined(child) for child in node[2])

    layout = layout_shape(output)
    assert joined(layout[0]), layout
    app = launch(exe, output)
    try:
        wait_for(app, "Go to Kick enters")
        assert saved_rows(db)[1] == moved
    finally:
        close(app)
    assert layout_shape(output) == layout
    report = dict(desktop=desktop, dpi=round(native.dpi * 96), rows=rows, moved=moved,
                  controls=states, restored_layout=layout)
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


def partial_cd(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    cue, rates = fixture(output / "music", "multiple")
    (cue.parent / "chapter-1.wav").rename(output / "offline.wav")
    rate, duration = rates[2], 30
    register_fixture(exe, output, cue.parent)
    config = settings(cue, 1)
    config.update(show_full_program=False, collection=dict(mode="tracks", subfolders=[]))
    stages = output / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, output, config)
    try:
        hwnd, point = wait_for(app, "Chapter Charlie")
        click_control(hwnd, point)
        click_control(hwnd, point)
        click(app, "Pause")
        wait_for(app, "Play")
        native = NativePlayer(hwnd, stages)
        entry, length = until(lambda: native.stage("wave_compact_paused") or None, "the paused entry")[-1][3:5]
        left, width = native.bounds()
        x = round(left + width * 0.4)
        add_at_pointer(app, native, x)
        frame = until(lambda: saved_rows(output / "dekzer-library.sqlite3") or None, "the fallback marker")[0][3]
        assert abs(frame - math.floor((x - left) / width * duration * rate)) <= 1
        click(app, "Now Playing actions")
        hwnd, next_point = wait_for(app, "Next Cue Point", role="MenuItem")
        since = performance_counter()
        click_control(hwnd, next_point)
        _, paused = native.scene(False, False, entry, length, since,
                                 lambda t: abs(t * rate - frame) < 2, duration)
        wait_for(app, "Play")

        # Move well away before selecting the marker again, this time in playback.
        since = performance_counter()
        native.click_x(round(left + width * 0.7))
        native.scene(False, False, entry, length, since, lambda t: t > 20, duration)
        click(app, "Play")
        click(app, "Now Playing actions")
        hwnd, previous = wait_for(app, "Previous Cue Point", role="MenuItem")
        since = performance_counter()
        click_control(hwnd, previous)
        _, playing = native.scene(False, True, entry, length, since,
                                  lambda t: -1 <= t * rate - frame < rate / 4, duration)
        wait_for(app, "Pause")
        report = dict(desktop=desktop, dpi=round(native.dpi * 96), missing="chapter-1.wav",
                      rate=rate, frame=frame, paused_seconds=paused, playing_seconds=playing)
        (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    finally:
        close(app)


def quit_during_save(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    cue, _ = fixture(output / "music", "multiple")
    register_fixture(exe, output, cue.parent)
    config = settings(cue, 1)
    config.update(show_full_program=False, collection=dict(mode="tracks", subfolders=[]))
    db_path = output / "dekzer-library.sqlite3"
    app = launch(exe, output, config)

    def cue_is_pinned():
        try:
            with cue.open("r+b"):
                return False
        except PermissionError:
            return True

    try:
        hwnd, point = wait_for(app, "Chapter Alpha")
        click_control(hwnd, point)
        click_control(hwnd, point)
        click(app, "Pause")
        wait_for(app, "Play")
        click(app, "Now Playing actions")
        hwnd, add = wait_for(app, "Add Cue Point at Playhead", role="MenuItem")
        dpi = user32.GetDpiForWindow(hwnd)
        until(lambda: not cue_is_pinned(), "the marker observation to release its CUE lease")
        assert not saved_rows(db_path)
        with closing(sqlite3.connect(db_path, isolation_level=None)) as lock:
            lock.execute("BEGIN IMMEDIATE")
            click_control(hwnd, add)
            # The edit holds its CUE lease while the external writer blocks
            # its transaction. Normal window close invokes the Quit barrier.
            until(cue_is_pinned, "the submitted edit to pin its CUE sheet")
            user32.SendMessageW(hwnd, 0x0010, 0, 0)
            wait_for(app, "Saving changes…", timeout=2)
            # Replay the last cue click and the application New Playlist shortcut.
            click_control(hwnd, add)
            modified_key(hwnd, 0x11, ord("N"))
            assert cue_is_pinned() and not saved_rows(db_path), "Quit must wait for the pending edit"
            lock.rollback()
        assert app.wait(10) == 0
        with closing(sqlite3.connect(db_path)) as db:
            assert db.execute("SELECT COUNT(*) FROM playlists").fetchone()[0] == 0
        saved = saved_rows(db_path)
        assert len(saved) == 1 and saved[0][1:3] == ("Cue 1", 0xE7AB46), saved
    finally:
        close(app)

    app = launch(exe, output)
    try:
        wait_for(app, "Play")
        click(app, "Now Playing actions")
        click(app, "Show Cue Points", role="MenuItem")
        wait_for(app, "Play Cue 1")
        assert saved_rows(db_path) == saved
    finally:
        close(app)
    report = dict(desktop=desktop, dpi=dpi, pending_at_quit=True, late_edit_committed=False,
                  reopened=True, marker=saved[0])
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    cases = parser.add_mutually_exclusive_group()
    journeys = {
        "--standalone": (standalone, "Exercise Track ordering and playhead editing"),
        "--partial-cd": (partial_cd, "Exercise a CD with an unavailable source"),
        "--quit-during-save": (quit_during_save, "Quit while a cue point write is blocked"),
    }
    for flag, (_, help_text) in journeys.items():
        cases.add_argument(flag, dest="case", action="store_const", const=flag, help=help_text)
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            test = journeys[args.case][0] if args.case else journey
            test(args.exe, args.output)
        except Exception:
            (args.output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        flags = [args.case] if args.case else []
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.output),
             "--worker", *flags], 180)
