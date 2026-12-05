"""Operate the player's transport natively in a silent, private Windows desktop.

Plays the reference fixture, switches the timeline to the whole CD with
Alt+W, seeks with the slider by pointer and by keyboard, and shows the
overview waveform from the timeline's own menu and back. Playback must
continue through every switch, and the choice must be saved with the
workspace. Every input goes only to the window this run creates.

    python tools/qualify_transport.py <dekzer.exe> <test.exe> <output>
"""
import argparse
import ctypes as C
import json
import re
import sys
import time
import traceback
from ctypes import wintypes as W
from pathlib import Path

from capture_interface import modified_key
from capture_reference_workspaces import (capture, focus, launch, named_controls, play, playing, powershell,
                                          press, resize, seed, workspaces)
from private_desktop import run
from qualify_music_browser import close, right_click, wait_for
from qualify_spectrum import click_control

user32 = C.windll.user32
SLIDER = "Playback position"
TOGGLE = "Show Overview Waveform"


def value(hwnd, name):
    """The value a control reports through UI Automation."""
    lines = powershell(hwnd, r"""
$c = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $env:DEKZER_NAME)
$e = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $c)
$p = $null
if ($e -and $e.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $p.Current.Value }
""", DEKZER_NAME=name)
    return lines[0] if lines else None


def seconds(text):
    minutes, rest = text.split(":")
    return int(minutes) * 60 + int(rest)


def position(hwnd):
    """The slider's position and length in seconds."""
    text = value(hwnd, SLIDER)
    match = re.fullmatch(r"(\d+:\d\d) of (\d+:\d\d)", text or "")
    return (seconds(match[1]), seconds(match[2])) if match else None


def control(hwnd, name):
    return next((c for c in named_controls(hwnd) if c["name"] == name), None)


def screen(x, y):
    return W.POINT(round(x), round(y))


def wait(check, timeout=6.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.2)
    return check()


def choose(process, hwnd, point, item):
    """Open the context menu at `point` and choose `item`."""
    right_click(hwnd, W.POINT(point.x, point.y))
    _, target = wait_for(process, item, timeout=4)
    click_control(hwnd, target)
    time.sleep(0.6)


def lane_point(hwnd):
    """A point on the overview waveform, along the client area's lower edge."""
    rect = W.RECT()
    user32.GetClientRect(hwnd, C.byref(rect))
    scale = (user32.GetDpiForWindow(hwnd) or 96) / 96
    point = W.POINT(rect.right // 2, rect.bottom - round(24 * scale))
    user32.ClientToScreen(hwnd, C.byref(point))
    return point


def journey(exe, test_exe, output):
    profile = output / "profile"
    # Keep the same recording active through UI Automation and both captures.
    # The next queue item has a different duration even in Full CD scope.
    root, expanded = seed(test_exe, profile, recording_seconds=100)
    center = workspaces(root, expanded)["listening"]
    checks, notes = {}, {}
    process = launch(exe, profile, center, "native")
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        resize(hwnd, 1440, 900)
        time.sleep(0.8)
        notes["played"] = play(process, ["Chapter 05", "Chapter 02"])
        checks["Playback starts with the slider shown"] = bool(wait(lambda: playing(hwnd) and control(hwnd, SLIDER)))
        track = wait(lambda: position(hwnd))
        notes["track"] = track

        # The whole CD: the slider's length becomes the program's.
        modified_key(hwnd, 0x12, ord("W"))
        disc = wait(lambda: (p := position(hwnd)) and p[1] > (track or (0, 0))[1] + 10 and p)
        notes["disc"] = disc
        checks["Alt+W shows the whole CD on the slider"] = bool(disc)
        checks["The scope switch reports the whole CD"] = control(hwnd, "Full CD scope") is not None
        capture(hwnd, output / "slider-disc.png")

        # A click at two fifths of the slider seeks there, leaving the rest of
        # the CD to play through the switches below.
        bar = control(hwnd, SLIDER)
        target = screen(bar["x"] + bar["width"] * 0.4, bar["y"] + bar["height"] / 2)
        click_control(hwnd, target)
        clicked = wait(lambda: (p := position(hwnd)) and abs(p[0] - 0.4 * p[1]) <= 3 and p, timeout=4)
        notes["clicked"] = clicked
        checks["Clicking the slider seeks to that point"] = bool(clicked)

        # Right Arrow moves playback five seconds on.
        if focus(hwnd, SLIDER) and clicked:
            before = position(hwnd)
            press(hwnd, 0x27)
            after = wait(lambda: (p := position(hwnd)) and p[0] >= before[0] + 4 and p, timeout=4)
            notes["keyboard"] = [before, after]
            checks["Right Arrow on the slider seeks forward"] = bool(after)
        else:
            checks["Right Arrow on the slider seeks forward"] = False

        # Volume has its own keyboard target and uses the same gain as mute.
        level = control(hwnd, "Volume")
        if level and level["kind"] == "Slider" and focus(hwnd, "Volume"):
            press(hwnd, 0x24)
            muted = wait(lambda: value(hwnd, "Volume") == "0%" and control(hwnd, "Unmute"))
            press(hwnd, 0x27)
            checks["Volume keys update gain and mute state"] = bool(
                muted and wait(lambda: value(hwnd, "Volume") == "5%" and control(hwnd, "Mute")))
        else:
            checks["Volume keys update gain and mute state"] = False

        # The timeline's menu shows the overview waveform; playback goes on.
        bar = control(hwnd, SLIDER)
        choose(process, hwnd, screen(bar["x"] + bar["width"] * 0.3, bar["y"] + bar["height"] / 2), TOGGLE)
        checks["The timeline menu shows the overview waveform"] = bool(wait(lambda: control(hwnd, SLIDER) is None))
        checks["Playback continues while the waveform is shown"] = playing(hwnd)
        time.sleep(1.5)
        capture(hwnd, output / "waveform-disc.png")

        # And back from the waveform's own menu.
        choose(process, hwnd, lane_point(hwnd), TOGGLE)
        back = wait(lambda: position(hwnd))
        checks["The waveform menu shows the slider again"] = bool(back)
        checks["Playback continues after switching back"] = playing(hwnd)
        checks["The scope is unchanged by switching"] = bool(back and disc and back[1] == disc[1])
        notes["back"] = back

        # The waveform is the saved choice.
        bar = control(hwnd, SLIDER)
        if bar:
            choose(process, hwnd, screen(bar["x"] + bar["width"] * 0.3, bar["y"] + bar["height"] / 2), TOGGLE)
        time.sleep(1.0)
    finally:
        close(process)
    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    checks["The workspace saves the overview waveform"] = saved.get("timeline") == "waveform"
    checks["The workspace saves the whole-CD scope"] = saved.get("full_cd") is True
    result = dict(checks=checks, notes=notes, passed=all(checks.values()))
    (output / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            result = journey(args.exe, args.test_exe, args.output)
        except BaseException:
            (args.output / "transport-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
        print(json.dumps(result["checks"], indent=2))
        sys.exit(0 if result["passed"] else 1)
    args.output.mkdir(parents=True, exist_ok=False)
    run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
         str(args.output), "--worker"], 600)
