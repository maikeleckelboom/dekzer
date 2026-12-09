"""Exercise the workspace regions on a private desktop.

A version 3 Listening layout with its trailing column hidden opens with that
dock still hidden. Shown, the narrow dock under the trailing corner shows all
of its tabs. Artwork dragged from the trailing dock into the main area stays
visible while either dock is hidden or shown, a new Music Browser tab opens
without revealing a dock, and a restart restores every region as it was left.

    python tools/qualify_workspace_regions.py <dekzer.exe> <test.exe> <output>
"""
import argparse
import json
from pathlib import Path
import sys
import time
import traceback
from ctypes import wintypes as W

import capture_reference_workspaces as reference
from private_desktop import run
from capture_interface import modified_key
from qualify_music_browser import click, close, launch, panel, tabs, wait_for
from qualify_workspace_dock import center, drag, tab, visible_tabs
from workspace_layout import LAYOUT_VERSION


def names(hwnd):
    return [t[0] for t in visible_tabs(hwnd)]


def saved_layout(profile):
    return json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))["layout"]


def keys(node):
    yield node["panel_name"]
    for child in node["children"]:
        yield from keys(child)


def check_default_placement(exe, profile, root, checks):
    # The user's only browser is in the right dock and the center is empty.
    # Ctrl+T copies its view. Duplicate Tab copies the selected instance.
    side = tabs(reference.browser(1, root, "tracks"), panel("history", 2))
    config = reference.settings(tabs())
    config["layout"] = dict(version=LAYOUT_VERSION, center=tabs(),
                            right_dock=dict(panel=side, placement="right", size=440, open=True))
    process = launch(exe, profile, config)
    try:
        hwnd, _ = wait_for(process, "Opening Notes")
        reference.resize(hwnd, 1440, 900)
        click(process, "Reference Library", role="TabItem")
        before = tab(visible_tabs(hwnd), "Reference Library")
        reference.mouse(hwnd, 0x204, center(before), 2)
        reference.mouse(hwnd, 0x205, center(before), 0)
        click(process, "Duplicate Tab")
        click(process, "Hide Right Dock")
        wait_for(process, "Opening Notes")
        checks["duplicating a sidebar tab opens the copy in the center"] = "Queue History" not in names(hwnd)
        click(process, "Show Right Dock")
        right = max((t for t in visible_tabs(hwnd) if t[0] == "Reference Library"), key=lambda t: t[1])
        reference.mouse(hwnd, 0x201, center(right), 1)
        reference.mouse(hwnd, 0x202, center(right), 0)
        modified_key(hwnd, 0x11, ord("T"))
        click(process, "Hide Right Dock")
        checks["Ctrl+T from a sidebar creates a central browser"] = names(hwnd).count("Reference Library") == 2
        modified_key(hwnd, 0x12, ord("Q"))
        wait_for(process, "Queue", role="TabItem")
        wait_for(process, "Show Right Dock")
    finally:
        close(process)
    layout = saved_layout(profile)
    checks["a fresh Queue opens in the center"] = "dekzer.queue" in set(keys(layout["center"]))
    checks["the original sidebar browser keeps its identity and location"] = (
        layout["right_dock"]["panel"]["children"][0]["info"]["panel"]["id"] == 1
        and list(keys(layout["right_dock"]["panel"])).count("dekzer.browser") == 1
        and not layout["right_dock"]["open"] and not layout.get("left_dock"))


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, _ = reference.seed(test_exe, profile)
    checks = {}
    result = {"checks": checks}
    # Listening as version 3 wrote it: the sidebars are outer columns, and
    # the trailing one, holding Queue and Artwork, was hidden.
    layout = reference.split(0, [250, 890, 300],
                             tabs(panel("library", 2)),
                             tabs(reference.browser(1, root, "tracks"), panel("waveform", 5)),
                             tabs(panel("queue", 3), panel("artwork", 4)))
    config = reference.settings(layout)
    config["workspace"]["right_hidden"] = True
    process = launch(exe, profile, config)
    try:
        hwnd, _ = wait_for(process, "Opening Notes")
        result["dpi"] = reference.resize(hwnd, 1440, 900)
        time.sleep(0.4)
        shown = names(hwnd)
        result["converted"] = shown
        checks["hidden trailing column opens as a hidden dock"] = (
            "Library" in shown and "Queue" not in shown and "Artwork" not in shown)

        click(process, "Show Right Dock")
        time.sleep(0.6)
        # Under the trailing corner, the narrow dock's strip takes a row of
        # its own rather than hiding a tab.
        shown = names(hwnd)
        checks["the narrow dock under the corner shows every tab"] = (
            "Queue" in shown and "Artwork" in shown)
        click(process, "Artwork", role="TabItem")
        checks["Artwork tab is selected before hiding"] = (
            reference.selected_tab(hwnd, ["Artwork", "Queue"]) == "Artwork")
        click(process, "Hide Right Dock")
        wait_for(process, "Show Right Dock")
        checks["right button hides the dock with Artwork selected"] = "Artwork" not in names(hwnd)
        click(process, "Show Right Dock")
        checks["showing the dock retains its selected tab"] = (
            reference.selected_tab(hwnd, ["Artwork", "Queue"]) == "Artwork")
        before = visible_tabs(hwnd)
        artwork = tab(before, "Artwork")
        browser = tab(before, "Reference Library")
        # The dock's tabs start at its leading edge. Drop just inside
        # the main area's trailing edge, mid-height, to split it.
        sidebar = min(tab(before, "Queue")[1], artwork[1])
        edge = W.POINT(sidebar - round(40 * result["dpi"] / 96), browser[2] + 300)
        drag(hwnd, artwork, edge)
        time.sleep(0.4)
        moved = visible_tabs(hwnd)
        artwork, browser, queue = (tab(moved, n) for n in ("Artwork", "Reference Library", "Queue"))
        result["after_move"] = moved
        checks["Artwork joins the main area beside the browser"] = (
            abs(artwork[2] - browser[2]) <= 2 and browser[1] < artwork[1] < queue[1])

        click(process, "Hide Right Dock")
        time.sleep(0.3)
        shown = names(hwnd)
        checks["hiding the trailing dock keeps Artwork"] = "Queue" not in shown and "Artwork" in shown
        click(process, "Hide Left Dock")
        time.sleep(0.3)
        shown = names(hwnd)
        checks["hiding the leading dock keeps Artwork"] = "Library" not in shown and "Artwork" in shown
        reference.capture(hwnd, output / "both-docks-hidden.png")

        # Ctrl+T opens a browser in the main area and reveals no sidebar.
        click(process, "Reference Library")
        count = shown.count("Reference Library")
        modified_key(hwnd, 0x11, ord("T"))
        time.sleep(0.6)
        shown = names(hwnd)
        result["after_new_tab"] = shown
        checks["a new browser tab reveals no dock"] = (
            shown.count("Reference Library") == count + 1 and "Library" not in shown
            and "Queue" not in shown)
        modified_key(hwnd, 0x11, ord("W"))
        time.sleep(0.4)
    finally:
        close(process)

    saved = saved_layout(profile)
    result["saved"] = dict(version=saved.get("version"),
                           left=saved.get("left_dock", {}).get("open"),
                           right=saved.get("right_dock", {}).get("open"))
    checks["saved as docks with both docks hidden"] = (
        saved.get("version") == 4 and saved["left_dock"]["open"] is False
        and saved["right_dock"]["open"] is False)
    checks["Artwork saved in the main area"] = "dekzer.artwork" in set(keys(saved["center"]))

    process = launch(exe, profile)
    try:
        hwnd, _ = wait_for(process, "Artwork", role="TabItem")
        reference.resize(hwnd, 1440, 900)
        time.sleep(0.4)
        shown = names(hwnd)
        result["restored"] = shown
        checks["restart keeps both docks hidden and Artwork shown"] = (
            "Library" not in shown and "Queue" not in shown and "Artwork" in shown)
        click(process, "Show Left Dock")
        time.sleep(0.3)
        shown = names(hwnd)
        checks["showing the leading dock shows only it"] = (
            "Library" in shown and "Queue" not in shown and "Artwork" in shown)
        reference.capture(hwnd, output / "restored.png")
    finally:
        close(process)

    check_default_placement(exe, profile, root, checks)

    (output / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    failed = [name for name, passed in checks.items() if not passed]
    if failed:
        raise RuntimeError(", ".join(failed))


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
        except Exception:
            (args.output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 240)
