"""Exercise release-page scrolling, Favorite disclosure and artwork playback on a private desktop."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
from pathlib import Path
import sys
import traceback

from capture_interface import control_rects, hover, modified_key, press
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import capture, named_controls, resize
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import browser_states, click, close, launch, right_click, wait_for
from qualify_spectrum import click_control, print_window
from qualify_waveform import screen_point, wheel


def heart_contrast(hwnd, bounds):
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise RuntimeError("Missing native frame bounds")
    x, y, width, height = bounds
    x, y = x + width // 2 - frame.left, y + height // 2 - frame.top
    patch = print_window(hwnd).convert("L").crop((x - 9, y - 9, x + 10, y + 10))
    low, high = patch.getextrema()
    return high - low


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    current, prefs, _ = scenarios(root, albums, profile / "Presentation Library")["release-cue"]
    workspace = profile / "workspace-v1.json"
    app = launch(exe, profile, settings(current, prefs))
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1240, 670)
        wait_for(app, "Remove from Favorites")
        toolbar, art, add, heart = control_rects(
            hwnd, ["Location", "Play Live Set", "Add to Playlist", "Remove from Favorites"])
        play = control_rects(hwnd, ["Play"], min_y=add[1])[0]
        assert play[1] == add[1] and play[3] == add[3] and add[2] == add[3], (play, add)
        hover(hwnd, toolbar[0] + 8, toolbar[1] + 8)
        until(lambda: heart_contrast(hwnd, heart) == 0, message="hidden saved Favorite")
        y = heart[1] + heart[3] // 2
        hover(hwnd, art[0] + art[2] + 30, y)
        until(lambda: heart_contrast(hwnd, heart) > 30, message="row-wide Favorite disclosure")
        assert control_rects(hwnd, ["Remove from Favorites"])[0] == heart
        capture(hwnd, output / "favorite-hover.png")
        hover(hwnd, toolbar[0] + 8, toolbar[1] + 8)
        control_rects(hwnd, ["Remove from Favorites"], focus=True)
        press(hwnd, 0x0D)
        def same_slot(label):
            return any((r["x"], r["y"], r["width"], r["height"]) == heart
                       for r in named_controls(hwnd) if r["name"] == label)
        until(lambda: same_slot("Add to Favorites"), message="Enter cleared only the focused Favorite")
        until(lambda: heart_contrast(hwnd, heart) > 30, message="visible focused outline heart")
        press(hwnd, 0x20)
        until(lambda: same_slot("Remove from Favorites"), message="Space restored the focused Favorite")
        capture(hwnd, output / "favorite-focus.png")
        # Extend across two musical rows, then open the context menu on the selection.
        title_x = art[0] + art[2] + 30
        click_control(hwnd, W.POINT(title_x, y))
        modified_key(hwnd, 0x10, 0x28)
        right_click(hwnd, W.POINT(title_x, y))
        wait_for(app, "Add 2 Tracks to Queue")
        press(hwnd, 0x1B)
        until(lambda: "Add 2 Tracks to Queue" not in {c["name"] for c in named_controls(hwnd)},
              message="selection menu dismissed")
        click(app, "Play Live Set")
        wait_for(app, "Pause")
        target = screen_point(hwnd, .66, .64)
        hover(hwnd, target.x, target.y)
        wheel(hwnd, .66, .64, -1200)
        until(lambda: not any(c["name"] == "Play Live Set" for c in named_controls(hwnd)),
              message="release introduction scrolled out")
        assert control_rects(hwnd, ["Location"])[0] == toolbar
        capture(hwnd, output / "scrolled.png")
        visible_row = next(c["name"] for c in named_controls(hwnd)
                           if c["kind"] == "DataItem" and c["name"])
    finally:
        close(app)
    saved = browser_states(workspace)[1]["current"]["bookmark"]["viewport"]
    assert saved["anchor"] and saved["scroll"] > 0, saved
    queue = json.loads(workspace.read_text(encoding="utf-8"))["queue"]["queue"]["entries"]
    assert len(queue) == 21 and queue[0]["track"]["title"] == "Disc lead-in", queue
    app = launch(exe, profile)
    try:
        hwnd, _ = wait_for(app, visible_row)
        assert "Play Live Set" not in {c["name"] for c in named_controls(hwnd)}
    finally:
        close(app)
    restored = browser_states(workspace)[1]["current"]["bookmark"]["viewport"]
    assert restored["anchor"] == saved["anchor"], (restored, saved)
    assert abs(restored["within_row"] - saved["within_row"]) < 1, (restored, saved)
    (output / "result.json").write_text(json.dumps(dict(dpi=dpi, action_height_px=play[3],
        authored_queue=len(queue), favorite_geometry=heart, viewport=restored), indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output)
        except BaseException:
            (args.output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 180)
