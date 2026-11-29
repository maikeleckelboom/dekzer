"""Capture Disqro's interface slices and open menus for design review.

Seeds the reference fixture library, opens the Listening workspace in a
silent, private Windows desktop, starts playback and saves the whole window
together with crops of the title bar, tab strips, sidebar, Music Browser
toolbar, track rows and player. It then opens each menu that matters to
the composition (application, panel, Go, tab, track row, sidebar row and
player) and captures it open, and repeats the window in a narrow layout and
with the compact player waveform. Every input goes only to the window this
run creates; the listener's own profile is untouched.

    python tools/capture_design_slices.py <disqro.exe> <test.exe> <output>
"""
import argparse
import ctypes as C
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import traceback
from ctypes import wintypes as W

from PIL import Image

from capture_reference_workspaces import (capture, launch, named_controls, play, resize, seed,
                                          settings, workspaces)
from private_desktop import run
from qualify_music_browser import close, right_click, wait_for
from qualify_spectrum import click_control

user32 = C.windll.user32


def press(hwnd, key):
    user32.PostMessageW(hwnd, 0x0100, key, 0)
    user32.PostMessageW(hwnd, 0x0101, key, 0xC0000000)


def hover(hwnd, point):
    p = W.POINT(point.x, point.y)
    user32.ScreenToClient(hwnd, C.byref(p))
    user32.SendMessageW(hwnd, 0x200, 0, (p.y << 16) | (p.x & 0xffff))


def window_origin(hwnd):
    rect = W.RECT()
    C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(rect), C.sizeof(rect))
    return rect.left, rect.top


def control(hwnd, name, kind=None):
    for c in named_controls(hwnd):
        if c["name"] == name and (kind is None or c["kind"] == kind):
            return c
    return None


def crop(path, out, box, scale):
    image = Image.open(path)
    l, t, r, b = (round(v * scale) for v in box)
    image.crop((l, t, min(r, image.width), min(b, image.height))).save(out)


def slices(path, out, scale, width, height, player):
    """Crops in logical pixels of a full window capture."""
    crop(path, out / "slice-title-bar.png", (0, 0, width, 46), scale)
    crop(path, out / "slice-sheets-and-sidebar.png", (0, 46, 250, height - player), scale)
    crop(path, out / "slice-tabs-and-toolbar.png", (250, 46, width - 300, 46 + 36 + 42 + 32), scale)
    crop(path, out / "slice-track-rows.png", (250, 46 + 36 + 42, width - 300, 46 + 36 + 42 + 32 * 9), scale)
    crop(path, out / "slice-player.png", (0, height - player, width, height), scale)


def open_menu(process, hwnd, out, name, label, *, kind=None, right=False, submenu=None, settle=0.5):
    """Open a menu from the named control and capture the window."""
    c = control(hwnd, label, kind)
    if c is None:
        return f"missing {label}"
    point = W.POINT(c["x"] + c["width"] // 2, c["y"] + c["height"] // 2)
    if right:
        right_click(hwnd, point)
    else:
        click_control(hwnd, point)
    time.sleep(settle)
    if submenu:
        s = control(hwnd, submenu)
        if s:
            hover(hwnd, W.POINT(s["x"] + s["width"] // 2, s["y"] + s["height"] // 2))
            time.sleep(settle)
    capture(hwnd, out / f"menu-{name}.png")
    press(hwnd, 0x1B)
    press(hwnd, 0x1B)
    time.sleep(0.3)
    return "ok"


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, expanded = seed(test_exe, profile)
    spaces = workspaces(root, expanded)
    results = {}
    process = launch(exe, profile, spaces["listening"], "native")
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        dpi = resize(hwnd, 1440, 900)
        scale = dpi / 96
        time.sleep(1)
        play(process, ["Chapter 03"])
        time.sleep(2.5)
        whole = output / "window-1440.png"
        capture(hwnd, whole)
        slices(whole, output, scale, 1440, 900, 140)
        results["menus"] = {
            "workspace": open_menu(process, hwnd, output, "workspace", "Workspace"),
            "panels": open_menu(process, hwnd, output, "panels", "Workspace", submenu="Panels"),
            "panel": open_menu(process, hwnd, output, "panel", "Panel menu"),
            "go": open_menu(process, hwnd, output, "go", "Panel menu", submenu="Go"),
            "view": open_menu(process, hwnd, output, "view", "View · Tracks"),
            "tab": open_menu(process, hwnd, output, "tab", "Reference Library", kind="TabItem", right=True),
            "row": open_menu(process, hwnd, output, "row", "Chapter 05", right=True),
            "sidebar": open_menu(process, hwnd, output, "sidebar", "Evening Session", right=True),
            "now-playing": open_menu(process, hwnd, output, "now-playing", "Now Playing actions"),
        }
        # The player's own presentation menu, from its empty surface.
        play_button = control(hwnd, "Pause") or control(hwnd, "Play")
        if play_button:
            point = W.POINT(play_button["x"] + round(260 * scale), play_button["y"] + play_button["height"] // 2)
            right_click(hwnd, point)
            time.sleep(0.5)
            capture(hwnd, output / "menu-player.png")
            press(hwnd, 0x1B)
            time.sleep(0.3)
        # Hover and keyboard focus in the sidebar.
        row = control(hwnd, "Artists")
        if row:
            hover(hwnd, W.POINT(row["x"] + row["width"] // 2, row["y"] + row["height"] // 2))
            time.sleep(0.4)
            crop_path = output / "state-sidebar-hover.png"
            capture(hwnd, crop_path)
        heading = control(hwnd, "Browse Playlists")
        if heading:
            hover(hwnd, W.POINT(heading["x"] + heading["width"] // 2, heading["y"] + heading["height"] // 2))
            time.sleep(0.4)
            capture(hwnd, output / "state-heading-hover.png")
        resize(hwnd, 1100, 720)
        time.sleep(1)
        capture(hwnd, output / "window-1100.png")
        results["playing"] = control(hwnd, "Pause") is not None
    finally:
        close(process)
    # The compact player waveform, from the same saved workspace.
    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    saved["wave_layout"] = "compact"
    (profile / "workspace-v1.json").write_text(json.dumps(saved), encoding="utf-8")
    process = launch_saved(exe, profile)
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        resize(hwnd, 1440, 900)
        time.sleep(1)
        play(process, ["Chapter 03"])
        time.sleep(2.5)
        capture(hwnd, output / "window-compact-1440.png")
        crop(output / "window-compact-1440.png", output / "slice-player-compact.png",
             (0, 900 - 140, 1440, 900), scale)
    finally:
        close(process)
    # The Library workspace, with two sheets in the sidebar.
    process = launch(exe, profile, spaces["library"], "native")
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        resize(hwnd, 1440, 900)
        time.sleep(1.5)
        capture(hwnd, output / "window-library-1440.png")
        crop(output / "window-library-1440.png", output / "slice-library-sheets.png", (0, 46, 520, 260), scale)
        sheet = control(hwnd, "Locations", "TabItem")
        if sheet:
            hover(hwnd, W.POINT(sheet["x"] + sheet["width"] // 2, sheet["y"] + sheet["height"] // 2))
            time.sleep(0.4)
            capture(hwnd, output / "state-sheet-hover.png")
            crop(output / "state-sheet-hover.png", output / "slice-sheet-hover.png", (0, 46, 520, 160), scale)
            click_control(hwnd, W.POINT(sheet["x"] + sheet["width"] // 2, sheet["y"] + sheet["height"] // 2))
            time.sleep(0.8)
            capture(hwnd, output / "window-locations-1440.png")
            crop(output / "window-locations-1440.png", output / "slice-locations-sheet.png",
                 (0, 46, 520, 520), scale)
    finally:
        close(process)
    # An inactive workspace tab at rest and under the pointer.
    process = launch(exe, profile, spaces["analysis"], "native")
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        resize(hwnd, 1440, 900)
        time.sleep(1.5)
        tab = control(hwnd, "Spectrum", "TabItem")
        if tab:
            left, top = window_origin(hwnd)
            box = ((tab["x"] - left) / scale - 220, (tab["y"] - top) / scale - 8,
                   (tab["x"] - left) / scale + 260, (tab["y"] - top) / scale + 52)
            capture(hwnd, output / "state-tab-rest.png")
            crop(output / "state-tab-rest.png", output / "slice-tab-rest.png", box, scale)
            hover(hwnd, W.POINT(tab["x"] + tab["width"] // 2, tab["y"] + tab["height"] // 2))
            time.sleep(0.4)
            capture(hwnd, output / "state-tab-hover.png")
            crop(output / "state-tab-hover.png", output / "slice-tab-hover.png", box, scale)
    finally:
        close(process)
    (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


def launch_saved(exe, profile):
    """Start the player with the workspace the previous run saved."""
    env = dict(os.environ, DISQRO_PROFILE_DIR=str(profile))
    with (profile / "native.log").open("ab") as log:
        return subprocess.Popen([exe, "--qualify-silent"], env=env, stdout=log, stderr=log)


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
            output = args.output if args.output.is_dir() else args.output.parent
            (output / "capture-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 600)
