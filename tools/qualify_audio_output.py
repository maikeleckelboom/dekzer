"""Exercise output selection with a silent WAV and disposable Windows profiles.

    python tools/qualify_audio_output.py <qualification-dekzer.exe> <new-output-directory>
"""
import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import sqlite3
import sys
import time
import traceback
import wave

from capture_interface import accessibility, control_rects, press
from capture_reference_workspaces import named_controls
from private_desktop import run, verify_worker
from qualify_music_browser import click, close, launch, panel, tabs, wait_for
from qualify_spectrum import find_window, screenshot
from workspace_layout import LAYOUT_VERSION


DEFAULT = "Follow system default"


def until(description, check):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.1)
    raise RuntimeError(f"Timed out waiting for {description}")


def dialog(process):
    """Audio Output… in the Dekzer menu opens Settings at its Audio page."""
    hwnd = click(process, "Dekzer menu", role="Button")
    click(process, "Audio Output…")
    wait_for(process, DEFAULT, role="RadioButton")
    return hwnd


def selected(hwnd, name):
    state = accessibility(hwnd, [name]).get(name, {})
    return state.get("role") == "ControlType.RadioButton" and state.get("selected")


def choose_key(hwnd, name, key):
    control_rects(hwnd, [name], focus=True)
    press(hwnd, key)
    until(f"selected {name}", lambda: selected(hwnd, name))


def capture_output(process, output):
    hwnd = wait_for(process)
    click(process, "Expand output details")
    wait_for(process, "Transport request: Play · Rendering: program")
    screenshot(hwnd, output / "selected-while-playing.png", attempts=3)
    return [c["name"] for c in named_controls(hwnd) if c["kind"] in {"Text", "RadioButton"}]


def journey(exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    profile = output / "profile"
    profile.mkdir()
    recordings = output / "Fixture recordings"
    recordings.mkdir()
    source = recordings / "Output qualification.wav"
    with wave.open(str(source), "wb") as file:
        file.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
        for _ in range(300):
            file.writeframesraw(bytes(8000 * 2))
    workspace = profile / "workspace-v1.json"
    browser = panel("browser", 1, current={"location": {"Folder": str(recordings)}, "mode": "tracks", "query": ""})
    layout = {"version": LAYOUT_VERSION, "center": tabs(browser)}
    settings = {"volume": 0.0, "layout": layout, "workspace": {"active": 1}}

    def saved():
        return json.loads(workspace.read_text(encoding="utf-8"))

    with exe.open("rb") as binary:
        report = {"desktop": desktop, "executableSha256": hashlib.file_digest(binary, "sha256").hexdigest()}
    process = launch(exe, profile, settings, source=source)
    try:
        wait_for(process, "Pause", role="Button")
        hwnd = dialog(process)
        report["dpi"] = ctypes.windll.user32.GetDpiForWindow(hwnd)
        assert selected(hwnd, DEFAULT)
        controls = named_controls(hwnd)
        outputs = [c["name"] for c in controls if c["kind"] == "RadioButton" and c["name"] != DEFAULT]
        assert outputs, "The WASAPI host did not expose a selectable endpoint"
        active = next((c["name"].removeprefix("Active output: ") for c in controls
                       if c["name"].startswith("Active output: ")), None)
        assert active in outputs, (active, outputs)
        endpoint = next((name for name in outputs if name != active), outputs[0])
        report.update(outputs=outputs, initialActive=active, selected=endpoint)
        choose_key(hwnd, endpoint, 0x0D)
        wait_for(process, f"Active output: {endpoint}")
        report["playingDetails"] = capture_output(process, output)
        press(hwnd, 0x1B)
        click(process, "Pause", role="Button")
        wait_for(process, "Play", role="Button")
        explicit = until("explicit profile selection", lambda: saved().get("output")
                         if isinstance(saved().get("output"), dict) else None)
        hwnd = dialog(process)
        choose_key(hwnd, DEFAULT, 0x20)
        wait_for(process, f"Active output: {active}")
        click(process, "Expand output details")
        wait_for(process, "Transport request: Pause · Rendering: idle")
        until("default policy write", lambda: saved().get("output") == "system_default")
        paused = saved()["queue"]
        click(process, endpoint, role="RadioButton")
        wait_for(process, f"Active output: {endpoint}")
        until("explicit policy write", lambda: saved().get("output") == explicit)
        click(process, "Back to Workspace", role="Button")
        wait_for(process, "Play", role="Button")
    except BaseException:
        if (hwnd := find_window(process.pid)):
            screenshot(hwnd, output / "failure.png")
        raise
    finally:
        close(process)
    final = saved()
    assert final["output"] == explicit and final["queue"]["queue"] == paused["queue"]
    assert abs(final["queue"]["position"] - paused["position"]) < 0.05, (final["queue"], paused)
    with sqlite3.connect(f"file:{profile / 'dekzer-library.sqlite3'}?mode=ro", uri=True) as db:
        history = db.execute("SELECT id, credited_us FROM listening_occurrences").fetchall()
    assert len(history) == 1 and history[0][1] > 0, history
    report.update(occurrences=history, pausedSeconds=paused["position"],
                  finalSeconds=final["queue"]["position"], stableId=explicit["device"]["id"])

    for selection in [endpoint, DEFAULT]:
        process = launch(exe, profile)
        try:
            hwnd = dialog(process)
            assert selected(hwnd, selection), selection
            choose_key(hwnd, DEFAULT, 0x20)
            click(process, "Back to Workspace", role="Button")
        finally:
            close(process)
    assert saved()["output"] == "system_default"

    # Inject a saved, absent endpoint only into this run's separate fixture.
    missing = output / "missing-profile"
    missing.mkdir()
    process = launch(exe, missing, {**settings, "output": {"device": {"id": "absent-fixture", "name": "Absent fixture"}}})
    try:
        hwnd = dialog(process)
        name = "Absent fixture (unavailable)"
        wait_for(process, "Selected output unavailable")
        state = accessibility(hwnd, [name])[name]
        assert state["selected"] and not state["enabled"], state
        wait_for(process, "Active output: None")
        click(process, "Retry output", role="Button")
        wait_for(process, "Selected output unavailable")
        screenshot(hwnd, output / "absent-on-restart.png")
        choose_key(hwnd, DEFAULT, 0x0D)
        wait_for(process, "Expand output details")
        report["absentPreferenceRecovered"] = True
    finally:
        close(process)
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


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
            if args.output.is_dir():
                (args.output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", __file__, str(args.exe), str(args.output), "--worker"], timeout=240)
