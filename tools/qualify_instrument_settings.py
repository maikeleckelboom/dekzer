"""Check that Stereo Field settings persist, natively, in a private desktop.

Chooses a representation from the panel's settings menu, quits, and expects
the instance and the type's preference in the saved workspace. Relaunches
with a second Stereo Field that has no settings of its own and one with an
invalid value: the first must start from the preference, the second keep
its valid settings. Restore Defaults must then return the instance and the
preference to the defaults. Nothing plays.

    python tools/qualify_instrument_settings.py <dekzer-qualification.exe> <output>
"""
import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

from qualify_music_browser import close, wait_for
from qualify_spectrum import click_control
from workspace_layout import LAYOUT_VERSION

KEY = "dekzer.stereo-field"
CHOICE = "Polar level · folded"


def pane(identity, state=None):
    info = {"id": identity}
    if state is not None:
        info["state"] = state
    return {"panel_name": KEY, "children": [], "info": {"panel": info}}


def workspace(profile, panes, preferences=None):
    folder = str(profile)
    browser = {"panel_name": "dekzer.browser", "children": [],
               "info": {"panel": {"id": 1, "state": {"location": {"Folder": folder}, "folder": folder, "root": folder}}}}
    tabs = lambda *c: {"panel_name": "TabPanel", "children": list(c), "info": {"tabs": {"active_index": 0}}}
    fields = [tabs(p) for p in panes]
    stack = {"panel_name": "StackPanel", "children": fields, "info": {"stack": {"axis": 1, "sizes": [300] * len(fields)}}}
    center = {"panel_name": "StackPanel", "children": [tabs(browser), stack],
              "info": {"stack": {"axis": 0, "sizes": [500, 700]}}}
    record = {"volume": 0.0, "window": {"close_to_tray": False},
              "layout": {"version": LAYOUT_VERSION, "center": center}}
    if preferences is not None:
        record["workspace"] = {"preferences": preferences}
    return record


def launch(exe, profile, record=None):
    if record is not None:
        (profile / "workspace-v1.json").write_text(json.dumps(record), encoding="utf-8")
    env = dict(os.environ, DEKZER_PROFILE_DIR=str(profile))
    log = (profile / "native.log").open("ab")
    return subprocess.Popen([exe, "--qualify-silent"], env=env, stdout=log, stderr=log)


def saved(profile):
    record = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    states = {}

    def walk(node):
        if isinstance(node, dict):
            if node.get("panel_name") == KEY:
                info = node["info"]["panel"]
                states[info["id"]] = info.get("state")
            for value in node.values():
                walk(value)
        elif isinstance(node, list):
            for value in node:
                walk(value)
    walk(record.get("layout"))
    return states, record.get("workspace", {}).get("preferences", {})


def choose(process, *labels):
    for label in labels:
        hwnd, point = wait_for(process, label, timeout=12)
        click_control(hwnd, point)
        time.sleep(0.4)


def expect(condition, message, results):
    results.append({"check": message, "passed": bool(condition)})
    if not condition:
        raise RuntimeError(message)


def journey(exe, output):
    output.mkdir(parents=True, exist_ok=False)
    profile = output / "profile"
    profile.mkdir()
    results = []
    try:
        # 1. A choice from the menu is saved for the instance and the type.
        process = launch(exe, profile, workspace(profile, [pane(6)]))
        try:
            choose(process, "Stereo Field settings", "Representation", CHOICE)
        finally:
            close(process)
        states, preferences = saved(profile)
        expect(states[6]["axes"] == "Polar", "the instance keeps the chosen representation", results)
        expect(preferences.get(KEY, {}).get("axes") == "Polar", "the type remembers the choice", results)

        # 2. A new instance starts from the preference; an invalid value
        #    falls back alone; a restart keeps everything.
        record = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
        invalid = {"axes": "Spiral", "glow": "Luminous", "persistence": 3}
        record = workspace(profile, [pane(6, states[6]), pane(7), pane(8, invalid)],
                           record.get("workspace", {}).get("preferences"))
        process = launch(exe, profile, record)
        try:
            wait_for(process, "Stereo Field settings", timeout=20)
            time.sleep(1)
        finally:
            close(process)
        states, preferences = saved(profile)
        expect(states[6]["axes"] == "Polar", "a restart keeps the instance's settings", results)
        expect(states[7]["axes"] == "Polar", "a new instance starts from the type's preference", results)
        expect(states[8]["axes"] == "MidSide" and states[8]["glow"] == "Luminous"
               and states[8]["persistence"] == "Layered",
               "an invalid value falls back alone and the valid ones remain", results)

        # 3. Restore Defaults returns the instance and the preference to the defaults.
        process = launch(exe, profile, workspace(profile, [pane(6, states[6])], preferences))
        try:
            choose(process, "Stereo Field settings", "Restore Defaults")
        finally:
            close(process)
        states, preferences = saved(profile)
        expect(states[6]["axes"] == "MidSide" and states[6]["frame_rate"] == "Hz120",
               "Restore Defaults returns the instance to the defaults", results)
        expect(preferences.get(KEY, {}).get("axes") == "MidSide", "the preference follows Restore Defaults", results)
    finally:
        (output / "results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--desktop-worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.desktop_worker:
        journey(args.exe, args.output)
    else:
        from private_desktop import run
        if args.output.exists():
            parser.error("Use a new directory for each qualification")
        run([sys.executable, str(Path(__file__).resolve()), *sys.argv[1:], "--desktop-worker"], 300)
        print((args.output / "results.json").read_text(encoding="utf-8"))
