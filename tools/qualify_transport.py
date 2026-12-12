"""Operate the player's transport natively in a silent, private Windows desktop.

Plays the reference fixture, switches timeline scope through the slider menu
and Alt+W, seeks with the slider by pointer and by keyboard, and shows the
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

from capture_interface import hover, modified_key
from capture_reference_workspaces import (capture, drag, focus, launch, named_controls, play, playing,
                                          press, resize, seed, workspaces)
from private_desktop import run
from qualify_music_browser import click, close, right_click, wait_for
from qualify_spectrum import click_control
from ui_automation import window_query

user32 = C.windll.user32
SLIDER = "Playback position"
OVERVIEW = "Overview waveform position"
TOGGLE = "Show Overview Waveform"


def value(hwnd, name):
    """The value a control reports through UI Automation."""
    lines = window_query(hwnd, r"""
$c = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $env:DEKZER_NAME)
$e = $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $c)
$p = $null
if ($e -and $e.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $p.Current.Value }
""", DEKZER_NAME=name)
    return lines[0] if lines else None


def seconds(text):
    result = 0
    for component in text.split(":"):
        result = result * 60 + int(component)
    return result


def position(hwnd, name=SLIDER):
    """The timeline's position and length in seconds. Within a program the
    value also names the current chapter."""
    text = value(hwnd, name)
    match = re.fullmatch(r"(\d+(?::\d\d){1,2}) of (\d+(?::\d\d){1,2})(?:, .+)?", text or "")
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
    _, target = wait_for(process, item, timeout=4, role="MenuItem")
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
        notes["dpi"] = resize(hwnd, 1440, 900)
        time.sleep(0.8)
        notes["played"] = play(process, ["Chapter 05", "Chapter 02"])
        checks["Playback starts with the slider shown"] = bool(wait(lambda: playing(hwnd) and control(hwnd, SLIDER)))
        track = wait(lambda: position(hwnd))
        notes["track"] = track

        bar = control(hwnd, SLIDER)
        menu_point = screen(bar["x"] + bar["width"] / 2, bar["y"] + bar["height"] / 2)
        checks["Scope has no separate transport button"] = not control(hwnd, "Track scope")
        right_click(hwnd, W.POINT(menu_point.x, menu_point.y))
        _, full = wait_for(process, "Full CD", role="MenuItem")
        checks["The slider menu offers Track and Full CD"] = bool(wait_for(process, "Track", role="MenuItem"))
        capture(hwnd, output / "slider-menu.png")
        click_control(hwnd, full)
        disc = wait(lambda: (p := position(hwnd)) and track and p[1] > track[1] + 10 and p)
        notes["disc"] = disc
        checks["Choosing Full CD expands the playing timeline"] = bool(disc and playing(hwnd))
        choose(process, hwnd, menu_point, "Track")
        checks["Choosing Track restores the chapter timeline"] = bool(
            wait(lambda: (p := position(hwnd)) and track and p[1] == track[1]) and playing(hwnd))
        modified_key(hwnd, 0x12, ord("W"))
        checks["Alt+W restores the full CD"] = bool(wait(lambda: (p := position(hwnd)) and disc and p[1] == disc[1]))
        capture(hwnd, output / "slider-disc.png")
        pause = control(hwnd, "Pause")
        hover(hwnd, pause["x"] + pause["width"] // 2, pause["y"] + pause["height"] // 2)
        time.sleep(0.9)
        capture(hwnd, output / "play-tooltip.png")

        # A click at two fifths of the slider seeks there, leaving the rest of
        # the CD to play through the switches below.
        bar = control(hwnd, SLIDER)
        hover(hwnd, bar["x"] + bar["width"] // 5, bar["y"] + bar["height"] // 2)
        time.sleep(0.9)
        capture(hwnd, output / "chapter-tooltip.png")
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

        # Set gain through the rendered control. The stereo meters continue to
        # describe the signal while the independent slider describes the setting.
        def level_point(fraction):
            return screen(level["x"] + fraction * level["width"], level["y"] + level["height"] / 2)

        drag(hwnd, level_point(0.25), [level_point(n / 100) for n in range(30, 71, 5)])
        gain = value(hwnd, "Volume")
        checks["Dragging sets gain"] = gain is not None and abs(int(gain.rstrip("%")) - 70) <= 1
        capture(hwnd, output / "gain-interaction.png")
        point = level_point(0.7)
        user32.SendMessageW(hwnd, 0x20a, 120 << 16, (point.y << 16) | (point.x & 0xffff))
        adjusted = value(hwnd, "Volume")
        checks["Wheel raises gain"] = int(adjusted.rstrip("%")) > int(gain.rstrip("%"))
        notes["signal"] = [value(hwnd, "Master output " + channel) for channel in ("left", "right")]
        checks["Both meter lanes measure signal"] = all(
            re.match(r"-?\d+\.\d+ dBFS sample peak", reading or "") for reading in notes["signal"])
        right_click(hwnd, level_point(0.7))
        wait_for(process, "Sample peak snapshot")
        readings = [r["name"] for r in named_controls(hwnd) if re.fullmatch(r"(Left|Right)\s+-?\d+\.\d+ dBFS", r["name"])]
        notes["inspected_peaks"] = readings
        checks["Inspecting both sample peaks preserves gain"] = len(readings) == 2 and value(hwnd, "Volume") == adjusted
        capture(hwnd, output / "sample-peaks.png")
        press(hwnd, 0x1b)
        assert focus(hwnd, "Mute")
        press(hwnd, 0x20)
        checks["Space on Mute keeps playback running"] = bool(wait(lambda: control(hwnd, "Unmute")) and playing(hwnd))
        notes["muted_signal"] = [value(hwnd, "Master output " + channel) for channel in ("left", "right")]
        checks["Muting silences both measured lanes"] = all(
            reading and reading.startswith("-inf dBFS sample peak") for reading in notes["muted_signal"])
        assert focus(hwnd, "Unmute")
        press(hwnd, 0x0d)
        checks["Enter restores previous gain"] = bool(wait(lambda: value(hwnd, "Volume") == adjusted) and playing(hwnd))

        assert focus(hwnd, "Show playing artwork in panel")
        press(hwnd, 0x20)
        wait_for(process, "Following, keep this release")
        checks["Artwork opens beside the playing transport"] = bool(control(hwnd, SLIDER) and playing(hwnd)
                                                                      and not control(hwnd, "Exit Full Window"))
        capture(hwnd, output / "docked-artwork.png")
        click(process, "Go to Playing Track")
        click(process, "Go to release Live Set")
        checks["Release link opens the playing release"] = bool(wait(lambda: control(hwnd, "Artwork of Live Set")) and playing(hwnd))

        # Keep both representation switches inside this CD, including on slow
        # UI Automation runs where navigating artwork uses the rest of its tail.
        bar = control(hwnd, SLIDER)
        click_control(hwnd, screen(bar["x"] + bar["width"] * .1, bar["y"] + bar["height"] / 2))
        assert wait(lambda: (p := position(hwnd)) and p[1] == disc[1] and abs(p[0] - .1 * p[1]) <= 3)
        assert focus(hwnd, SLIDER)
        choose(process, hwnd, screen(bar["x"] + bar["width"] * 0.3, bar["y"] + bar["height"] / 2), TOGGLE)
        overview = wait(lambda: not control(hwnd, SLIDER) and position(hwnd, OVERVIEW))
        checks["The timeline menu shows the overview waveform"] = bool(overview and overview[1] == disc[1])
        # No refocus between changing the view, seeking and replaying the edit.
        press(hwnd, 0x25)
        checks["Left Arrow still seeks after switching to the overview"] = bool(
            overview and wait(lambda: (p := position(hwnd, OVERVIEW)) and p[0] <= overview[0] - 3))
        modified_key(hwnd, 0x11, ord("Z"))
        checks["Ctrl+Z restores the slider"] = bool(wait(lambda: position(hwnd)))
        modified_key(hwnd, 0x11, ord("Y"))
        checks["Ctrl+Y restores the overview"] = bool(wait(lambda: position(hwnd, OVERVIEW)))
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
    checks["The workspace saves the full-program scope"] = saved.get("show_full_program") is True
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
