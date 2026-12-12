"""Exercise mixed Queue tabs, duplication, reordering and a bottom split on a private desktop."""
import argparse
import json
from pathlib import Path
import sys
import traceback
from ctypes import wintypes as W

import capture_reference_workspaces as reference
from capture_interface import held_modifier, modified_key, press
from capture_visual_review import docked, workspace
from private_desktop import run
from qualify_music_browser import browser_states, click, close, launch, wait_for


def visible_tabs(hwnd):
    # Multiple browser instances at the same destination have the same title.
    return sorted((t["name"], t["x"], t["y"], t["width"], t["height"])
                  for t in reference.named_controls(hwnd) if t["kind"] == "TabItem")


def tab(tabs, name):
    return next(t for t in tabs if t[0] == name)


def geometry_matches(before, after):
    return len(before) == len(after) and all(
        a[0] == b[0] and all(abs(x - y) <= 2 for x, y in zip(a[1:], b[1:]))
        for a, b in zip(before, after))


def center(t):
    return W.POINT(t[1] + t[3] // 2, t[2] + t[4] // 2)


def drag(hwnd, source, end):
    start = center(source)
    path = [W.POINT(round(start.x + (end.x - start.x) * i / 24),
                    round(start.y + (end.y - start.y) * i / 24)) for i in range(1, 25)]
    reference.drag(hwnd, start, path)


def layout_shape(profile):
    def visit(node):
        info = node["info"]
        if "panel" in info:
            return [node["panel_name"], info["panel"]["id"]]
        kind = (["split", info["stack"]["axis"]] if "stack" in info
                else ["tabs", info["tabs"]["active_index"]])
        return [*kind, [visit(child) for child in node["children"]]]

    workspace = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    layout = workspace["layout"]
    docks = {side: [layout[side]["open"], visit(layout[side]["panel"])]
             for side in ("left_dock", "right_dock") if side in layout}
    return [visit(layout["center"]), docks]


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, expanded = reference.seed(test_exe, profile)
    checks = {}
    result = {"checks": checks}
    layout = reference.workspaces(root, expanded)["analysis"]
    def wave_settings(node):
        if node["panel_name"] == "dekzer.waveform":
            return node["info"]["panel"]["state"]
        return next((settings for child in node["children"]
                     if (settings := wave_settings(child)) is not None), None)
    expected_wave_settings = {"reverseTimeAxis": True}
    wave_settings(layout).update(expected_wave_settings)
    # The reference picture arranges Library in a center column. This journey
    # toggles a real side dock while preserving the other two nested groups.
    library, browser_column, instruments = layout["children"]
    widths = layout["info"]["stack"]["sizes"]
    center_tree = reference.split(0, widths[1:], browser_column, instruments)
    config = workspace(dict(center=center_tree, left=docked("left", widths[0], *library["children"])))
    process = reference.launch(exe, profile, center_tree, "native", workspace=config)
    try:
        hwnd, _ = wait_for(process, "Opening Notes")
        result["dpi"] = reference.resize(hwnd, 1440, 900)
        # The first chapter is visible above the nested divider at the operating height.
        reference.play(process, ["Chapter 01"])
        wait_for(process, "Pause")
        # reference.play selected Repeat All to keep the fixture running.
        wait_for(process, "Repeat all")
        click(process, "Dekzer menu")
        click(process, "Undo Change Repeat")
        wait_for(process, "Repeat off")
        click(process, "Dekzer menu")
        click(process, "Redo Change Repeat")
        wait_for(process, "Repeat all")
        checks["queue mode undo and redo during playback"] = reference.playing(hwnd)

        def player_bar():
            bar, = [c for c in reference.named_controls(hwnd) if c["name"] == "Player bar"]
            return bar

        original_bar = player_bar()
        start = visible_tabs(hwnd)
        browser = tab(start, "Reference Library")
        point = center(browser)
        reference.mouse(hwnd, 0x204, point, 2)
        reference.mouse(hwnd, 0x205, point, 0)
        click(process, "Duplicate Tab")
        before = visible_tabs(hwnd)
        checks["two visible browser instances"] = sum(t[0] == browser[0] for t in before) == 2

        # Showing the absent right dock offers its local picker. Only an
        # explicit selection puts a panel there.
        click(process, "Hide Left Dock")
        click(process, "Show Right Dock")
        wait_for(process, "Open a Panel Here", role="Button")
        checks["showing an empty sidebar creates no panel"] = "Queue History" not in [t[0] for t in visible_tabs(hwnd)]
        click(process, "Open a Panel Here")
        wait_for(process, "Queue History", role="MenuItem")
        checks["the picker only offers workspace panels"] = not any(
            c["name"] == "Player" and c["kind"] == "MenuItem" for c in reference.named_controls(hwnd))
        click(process, "Queue History", role="MenuItem")
        wait_for(process, "Queue History", role="TabItem")
        click(process, "Dekzer menu")
        click(process, "Undo Open Panel")
        wait_for(process, "Open a Panel Here", role="Button")
        click(process, "Dekzer menu")
        click(process, "Redo Open Panel")
        wait_for(process, "Queue History", role="TabItem")
        checks["opening the right dock kept the player in place"] = player_bar() == original_bar
        opened = [t[0] for t in visible_tabs(hwnd)]
        checks["right dock opens without moving Queue"] = (
            "Library" not in opened and opened.count("Queue") == 1
            and "Listening Statistics" in opened and "Queue History" in opened)
        with held_modifier(hwnd, 0x11, 0x12):
            press(hwnd, 0x27)
        wait_for(process, "Show Right Dock")
        hidden = [t[0] for t in visible_tabs(hwnd)]
        checks["right dock shortcut keeps both main-area tabs"] = (
            "Queue History" not in hidden and "Queue" in hidden and "Listening Statistics" in hidden)
        click(process, "Listening Statistics", role="TabItem")
        modified_key(hwnd, 0x12, ord("Q"))
        checks["Show Queue selects its existing tab and leaves the dock closed"] = (
            reference.selected_tab(hwnd, ["Listening Statistics", "Queue"]) == "Queue"
            and "Queue History" not in [t[0] for t in visible_tabs(hwnd)])
        click(process, "Show Left Dock")
        restored = visible_tabs(hwnd)
        result.update(before_hide=before, after_show=restored)
        checks["restored tab order and geometry"] = geometry_matches(before, restored)
        checks["playing after toggles"] = reference.playing(hwnd)
        checks["the player stayed below the workspace during dock toggles"] = player_bar() == original_bar

        # The split handle lies just to the left of the Waveform pane.
        wave = tab(restored, "Waveform")
        grip = W.POINT(wave[1] - round(2 * result["dpi"] / 96), wave[2] + wave[4] + 35)
        reference.drag(hwnd, grip, [W.POINT(grip.x + i * 4, grip.y) for i in range(1, 21)])
        resized = visible_tabs(hwnd)
        assert tab(resized, "Waveform")[1] > wave[1] + 40, (wave, tab(resized, "Waveform"))
        click(process, "Dekzer menu")
        click(process, "Undo Resize Split")
        checks["one undo reverses a continuous divider drag"] = geometry_matches(restored, visible_tabs(hwnd))
        click(process, "Dekzer menu")
        click(process, "Redo Resize Split")
        checks["one redo restores the final divider sizes"] = geometry_matches(resized, visible_tabs(hwnd))
        tabs = visible_tabs(hwnd)
        queue = tab(tabs, "Queue")
        statistics = tab(tabs, "Listening Statistics")
        # Move the right-hand tab before the left-hand one and require an actual swap.
        left, right = sorted((queue, statistics), key=lambda t: t[1])
        drag(hwnd, right, W.POINT(left[1] + left[3] // 4, center(left).y))
        tabs = visible_tabs(hwnd)
        checks["reordered within the group"] = tab(tabs, right[0])[1] < tab(tabs, left[0])[1]

        # Join an unrelated group through its strip; Undo must restore both
        # the original group and its instance without changing playback.
        wave = tab(tabs, "Waveform")
        drag(hwnd, tab(tabs, "Queue"), W.POINT(wave[1] + wave[3] + 8, center(wave).y))
        joined = visible_tabs(hwnd)
        checks["cross-group tab docking"] = (
            tab(joined, "Queue")[2] == tab(joined, "Waveform")[2] and
            tab(joined, "Queue")[1] > tab(joined, "Waveform")[1])
        click(process, "Dekzer menu")
        click(process, "Undo Move Panel")
        checks["undo restores both groups"] = geometry_matches(tabs, visible_tabs(hwnd))
        tabs = visible_tabs(hwnd)

        # The browser occupies the column from its first tab to Waveform and
        # ends above Queue's strip. Kit gives the side edges priority at corners.
        browser = tab(tabs, "Reference Library")
        wave = tab(tabs, "Waveform")
        queue = tab(tabs, "Queue")
        midpoint = (browser[1] + wave[1]) // 2
        drag(hwnd, queue, W.POINT(midpoint, queue[2] - round(12 * result["dpi"] / 96)))
        after = visible_tabs(hwnd)
        queue = tab(after, "Queue")
        checks["Queue split below browser and above its former companion"] = (
            abs(queue[1] - browser[1]) <= 2 and
            browser[2] < queue[2] < tab(after, "Listening Statistics")[2])
        checks["dock edits kept all instances"] = [t[0] for t in after] == [t[0] for t in before]
        checks["playing after dock edits"] = reference.playing(hwnd)
        checks["the player stayed in place after the split"] = player_bar() == original_bar
        reference.capture(hwnd, output / "split.png")
    finally:
        close(process)

    def saved_wave_settings():
        saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
        return wave_settings(saved["layout"]["center"])
    checks["waveform preference survived rearrangement"] = saved_wave_settings() == expected_wave_settings
    result["layout"] = layout_shape(profile)
    browser_ids = sorted(browser_states(profile / "workspace-v1.json"))
    result["browser_ids"] = browser_ids
    checks["two visible browser instances"] &= len(browser_ids) == 2 and 1 in browser_ids
    process = launch(exe, profile)
    try:
        hwnd, _ = wait_for(process, "Opening Notes")
        reference.resize(hwnd, 1440, 900)
        checks["restart restored tab geometry"] = geometry_matches(after, visible_tabs(hwnd))
    finally:
        close(process)
    checks["restart restored split axes, tab order, selection and IDs"] = layout_shape(profile) == result["layout"]
    checks["restart restored waveform preference"] = saved_wave_settings() == expected_wave_settings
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
             str(args.output), "--worker"], 300)
