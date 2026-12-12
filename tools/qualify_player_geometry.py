"""Exercise the player at the minimum window width with a registered hour-long track."""
import argparse
import json
import sqlite3
import sys
import traceback
import wave
from pathlib import Path

import numpy as np

import capture_reference_workspaces as native
from capture_interface import modified_key
from private_desktop import run, verify_worker
from qualify_music_browser import click, close, panel, register_fixture, right_click, tabs, wait_for
from qualify_settings import choice, middle, selected_choice, type_text
from qualify_spectrum import click_control
from qualify_transport import SLIDER, TOGGLE, control, position, screen, value, wait


def journey(exe, out):
    verify_worker()
    music = out / "music"
    music.mkdir()
    title = "Live at the Observatory · Complete evening performance"
    source = music / (title + ".wav")
    # One repeating stereo second keeps the fixture small in memory.
    t = np.arange(8000) / 8000
    pcm = np.stack([9000 * np.sin(t * 2 * np.pi * 220),
                    4500 * np.sin(t * 2 * np.pi * 330)], axis=1).astype("<i2").tobytes()
    with wave.open(str(source), "wb") as track:
        track.setparams((2, 2, 8000, 0, "NONE", "not compressed"))
        for _ in range(4665):
            track.writeframesraw(pcm)
    profile = out / "profile"
    profile.mkdir()
    register_fixture(exe, profile, music)
    layout = native.split(0, [710, 350], tabs(native.browser(1, None, "tracks")), tabs(panel("analysis", 2)))
    record = native.settings(layout)
    record.update(appearance=dict(theme="light", type_size="large", density="compact", figures="proportional"))
    record["workspace"]["overview_height"] = 40
    app = native.launch(exe, profile, layout, "native", workspace=record)
    notes = {}
    try:
        hwnd, _ = wait_for(app, title, timeout=30)
        notes["dpi"] = native.resize(hwnd, 1080, 680)
        native.play(app, [title])
        assert wait(lambda: position(hwnd) and position(hwnd)[1] == 4665)
        bar = control(hwnd, SLIDER)
        click_control(hwnd, screen(bar["x"] + bar["width"] * .85, bar["y"] + bar["height"] / 2))
        assert wait(lambda: position(hwnd)[0] >= 3600)
        click(app, "Analyze Library", role="Button")
        with sqlite3.connect((profile / "dekzer-analysis.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
            assert wait(lambda: db.execute("SELECT COUNT(*) FROM jobs WHERE state='running'").fetchone()[0], timeout=120)
            before = position(hwnd)
            assert wait(lambda: position(hwnd)[0] > before[0])
            notes["jobs_during_playback"] = db.execute("SELECT COUNT(*) FROM jobs WHERE state='running'").fetchone()[0]
            assert notes["jobs_during_playback"]
        native.capture(hwnd, out / "porcelain-analysis.png")
        native.resize(hwnd, 720, 460)
        modified_key(hwnd, 0x11, 0xbc)
        wait_for(app, "Back to Workspace")

        def geometry(label):
            controls = native.named_controls(hwnd)
            assert sum(r["name"] == "Player bar" for r in controls) == 1
            rows = {r["name"]: r for r in controls}
            slot, play = rows["Player bar"], rows["Pause"]
            (out / (label + "-controls.json")).write_text(json.dumps(list(rows.values()), indent=2))
            native.capture(hwnd, out / (label + ".png"))
            clocks = [next(r for r in rows.values() if r["name"] == name or r["name"].startswith(name + " "))
                      for name in ("Elapsed", "Duration")]
            # A long title and hour clocks must leave every control in the bar,
            # including both playback modes and the entire master fader.
            buttons = [rows[name] for name in (
                "Show playing artwork in panel", "Go to Playing Track", "Add to Favorites",
                "Now Playing actions", "Shuffle off", "Previous", "Pause", "Next",
                "Repeat all", "Mute", "Volume")]
            for r in [*buttons, *clocks]:
                assert slot["x"] <= r["x"] < r["x"] + r["width"] <= slot["x"] + slot["width"], (label, r)
                assert slot["y"] < r["y"] < r["y"] + r["height"] <= slot["y"] + slot["height"], (label, r)
            for left, right in zip(buttons, buttons[1:]):
                assert left["x"] + left["width"] <= right["x"], (label, left, right)
            # At minimum width the title takes the space left by the fixed
            # master. Play stays centered on the deck between the clocks.
            center = 2 * play["x"] + play["width"]
            assert abs(center - (clocks[0]["x"] + clocks[1]["x"] + clocks[1]["width"])) <= 3
            if label == "wide-slider":
                assert abs(center - (2 * slot["x"] + slot["width"])) <= 3
            else:
                assert center > 2 * slot["x"] + slot["width"]
            assert rows["Now Playing actions"]["x"] + rows["Now Playing actions"]["width"] <= clocks[0]["x"]
            assert clocks[1]["x"] + clocks[1]["width"] <= rows["Mute"]["x"]
            assert all(r["height"] <= 22 * notes["dpi"] / 96 for r in clocks)
            assert "1:17:45" in clocks[1]["name"] or value(hwnd, clocks[1]["name"]).endswith("1:17:45")
            clearance = play["y"] - slot["y"]
            cover = rows["Show playing artwork in panel"]
            meter = rows["Volume"]
            title = rows["Go to Playing Track"]
            credit = next(r for r in rows.values() if r["name"].startswith("Go to release "))

            def center_y(control):
                return control["y"] + control["height"] / 2
            row_center = center_y(slot) + notes["dpi"] / 192 if label.endswith("slider") else center_y(play)
            for item in (cover, meter):
                assert abs(center_y(item) - row_center) <= 1, (label, item, row_center)
            text_center = (title["y"] + credit["y"] + credit["height"]) / 2
            assert abs(text_center - center_y(cover)) <= 2 * notes["dpi"] / 96, (label, title, credit, cover)
            assert clearance >= play["height"] / 3 - 1, (label, clearance, play)
            if label == "compact-slider":
                assert clearance <= play["height"] / 3 + 3, clearance
                assert "Track scope" not in rows
            notes[label] = dict(slot=slot, play=play, clocks=clocks)

        native.resize(hwnd, 1280, 680)
        assert wait(lambda: control(hwnd, "Player bar")["width"] >= 1200 * notes["dpi"] / 96)
        geometry("wide-slider")
        native.resize(hwnd, 720, 460)
        assert wait(lambda: control(hwnd, "Player bar")["width"] <= 721 * notes["dpi"] / 96)
        geometry("compact-slider")
        bar = control(hwnd, SLIDER)
        right_click(hwnd, middle(bar))
        wait_for(app, "Track", role="MenuItem")
        assert not any(c["kind"] == "MenuItem" and c["name"].startswith("Full ")
                       for c in native.named_controls(hwnd))
        click(app, TOGGLE, role="MenuItem")
        assert wait(lambda: not control(hwnd, SLIDER))
        geometry("compact-overview")

        def appearance(group, selection):
            field = next(c for c in native.named_controls(hwnd) if c["kind"] == "Edit")
            click_control(hwnd, middle(field))
            modified_key(hwnd, 0x11, ord("A"))
            type_text(hwnd, group)
            option = wait(lambda: choice(hwnd, group, selection))
            assert option, (group, selection)
            click_control(hwnd, middle(option))
            assert wait(lambda: selected_choice(hwnd, group, selection))

        appearance("Density", "Comfortable")
        appearance("Text size", "Small")
        geometry("comfortable-overview")
        assert native.playing(hwnd)
    finally:
        close(app)
    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    assert saved["workspace"]["overview_height"] == 40
    # An explicit release request also works in a workspace containing only Queue.
    queue_only = tabs(panel("queue", 1))
    saved["layout"] = native.settings(queue_only)["layout"]
    queue = saved["queue"]["queue"]
    app = native.launch(exe, profile, queue_only, "native", workspace=saved)
    try:
        hwnd, _ = wait_for(app, "Go to Playing Track", timeout=30)
        release = wait(lambda: next((c for c in native.named_controls(hwnd)
                                     if c["name"].startswith("Go to release ")), None))
        assert release
        name = release["name"].removeprefix("Go to release ")
        click(app, release["name"])
        wait_for(app, "Artwork of " + name)
        notes["opened_release_from_queue"] = name
    finally:
        close(app)
    assert json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]["queue"] == queue
    (out / "result.json").write_text(json.dumps(notes, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.output)
        except BaseException:
            (args.output / "error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.output), "--worker"], 300)
