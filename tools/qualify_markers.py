"""Exercise saved cue points in a silent native player with a disposable mixed-rate CD."""
import argparse
from contextlib import closing
import json
import math
import os
from pathlib import Path
import sqlite3
import sys
import time
import traceback

from PIL import Image
from capture_interface import control_rects, modified_key, press
from private_desktop import run, verify_worker
from qualify_music_browser import click, close, launch, wait_for
from qualify_spectrum import click_control, screenshot, user32
from qualify_waveform import performance_counter, settings, wheel
from qualify_waveform_transport import NativePlayer, fixture, real, wait_for as until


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
    config = settings(cue, 1)
    config.update(full_cd=False, collection=dict(mode="tracks", subfolders=[]))
    stages = output / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, output, config)
    db_path = output / "library.sqlite3"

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
        menu("Add Cue Point at Playhead")
        first = until(lambda: rows() or None, "a persistent playhead cue point")[0]
        click(app, "Full CD")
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

        # Track scope singles out the second chapter for keyboard and editor actions.
        click(app, "Track")
        menu("Saved Cue Points (1)…")
        hwnd, _ = wait_for(app, "Edit Cue Point")
        control_rects(hwnd, ["Edit Cue Point"], focus=True)
        press(hwnd, 0x0D)
        wait_for(app, "Cue point name")
        replace_text("Cue point name", "Break")
        replace_text("Source frame", str(second[3] + 150))
        replace_text("Cue point color", "#E159AA")
        click(app, "Save")
        saved = until(lambda: (r := rows()) and r[1][1] == "Break" and r[1], "the edited cue point")
        assert saved == (second[0], "Break", 0xE159AA, second[3] + 150, second[4] + 1), saved
        screenshot(hwnd, output / "editor.png")
        click(app, "Close cue point editor", role="Button")
        # A clean reopen also checks that the edited name, frame, color and
        # transport position survive after the stacked dialogs release focus.
        close(app)
        stages = output / "reopened-stages.csv"
        os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
        app = launch(exe, output)
        hwnd, _ = wait_for(app, "Now Playing actions")
        native = NativePlayer(hwnd, stages)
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
        up = until(lambda: (r := marker_rows("up")) and min(r) > max(down) and r,
                   "the reversed vertical cue point")
        wheel(hwnd, 0.7, 0.4, 120, horizontal=True)
        wait_for(app, "Follow playback")
        inspecting = until(lambda: (r := marker_rows("inspection")) and r != up and r,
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
        menu("Saved Cue Points (1)…")
        wait_for(app, "Go to Break")
        control_rects(hwnd, ["Go to Break"], focus=True)
        since = performance_counter()
        press(hwnd, 0x20)
        restored.scene(False, False, 2, 3, since,
                       lambda t: abs(t * rates[1] - saved[3]) < 2, 12)
        wait_for(app, "Play")
        menu("Saved Cue Points (1)…")
        click(app, "Edit Break")
        click(app, "Remove")
        until(lambda: len(rows()) == 1, "removal after restart")
    finally:
        close(app)
    report = dict(desktop=desktop, dpi=round(native.dpi * 96), playhead_frame=first[3],
                  selected_frame=second[3], expected_frame=expected, moved_frame=saved[3],
                  marker_color=saved[2], paused_seek=True, playing_seek=True, reopened=True,
                  following_marker_columns=[a, b], vertical_marker_rows=[down, up, inspecting])
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


def partial_cd(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    cue, rates = fixture(output / "music", "multiple")
    (cue.parent / "chapter-1.wav").rename(output / "offline.wav")
    rate, duration = rates[2], 30
    config = settings(cue, 1)
    config.update(full_cd=False, collection=dict(mode="tracks", subfolders=[]))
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
        frame = until(lambda: saved_rows(output / "library.sqlite3") or None, "the fallback marker")[0][3]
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
    config = settings(cue, 1)
    config.update(full_cd=False, collection=dict(mode="tracks", subfolders=[]))
    db_path = output / "library.sqlite3"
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
            click(app, "Now Playing actions", timeout=2)
            click(app, "Add Cue Point at Playhead", role="MenuItem", timeout=2)
            assert cue_is_pinned() and not saved_rows(db_path), "Quit must wait for the pending edit"
            lock.rollback()
        assert app.wait(10) == 0
        saved = saved_rows(db_path)
        assert len(saved) == 1 and saved[0][1:3] == ("Cue Point", 0xE7AB46), saved
    finally:
        close(app)

    app = launch(exe, output)
    try:
        wait_for(app, "Play")
        click(app, "Now Playing actions")
        click(app, "Saved Cue Points (1)…", role="MenuItem")
        wait_for(app, "Go to Cue Point")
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
    cases.add_argument("--partial-cd", action="store_true", help="Exercise a CD with an unavailable source")
    cases.add_argument("--quit-during-save", action="store_true", help="Quit while a cue point write is blocked")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            test = quit_during_save if args.quit_during_save else partial_cd if args.partial_cd else journey
            test(args.exe, args.output)
        except Exception:
            (args.output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        flags = ["--quit-during-save"] if args.quit_during_save else ["--partial-cd"] if args.partial_cd else []
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.output),
             "--worker", *flags], 180)
