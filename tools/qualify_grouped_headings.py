"""Exercise grouped release and CD identity on a silent private Windows desktop."""
import argparse
import ctypes as C
import json
from pathlib import Path
import sys
import time
import traceback

from capture_music_presentation import seed, settings
from capture_reference_workspaces import capture, mouse, named_controls, press, resize
from private_desktop import run
from qualify_music_browser import browser_states, click, close, history, launch, right_click, wait_for
from qualify_spectrum import W, click_control, print_window


def snapshot(hwnd, output, name):
    controls = named_controls(hwnd)
    (output / f"{name}.json").write_text(json.dumps(controls, indent=2), encoding="utf-8")
    return controls


def centers(controls, prefix):
    # The row and its first cell share an accessible name.
    found = [c for c in controls if c["name"].startswith(prefix)]
    return [W.POINT(c["x"] + c["width"] // 2, c["y"] + c["height"] // 2)
            for c in sorted(found, key=lambda c: c["y"])]


def verify_tint(hwnd, release, disc, output, state):
    # PrintWindow crops its image to DWM's visible frame. Sample the blank
    # center of both release slices and of the neighboring disc divider.
    frame = W.RECT()
    result = C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame))
    assert result == 0, result
    x = release[0].x - frame.left
    ys = [p.y - frame.top for p in (release[0], release[-1], disc)]
    deadline = time.monotonic() + 3
    while True:
        image = print_window(hwnd)
        colors = [image.getpixel((x, y)) for y in ys]
        if colors[0] == colors[1] and colors[1] != colors[2]:
            return colors
        if time.monotonic() >= deadline:
            image.save(output / f"{state}-tint-failure.png")
            raise AssertionError(f"{state} release and disc background samples: {colors}")
        time.sleep(0.1)


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    cd1 = albums["Long Form (CD1)"]
    config = settings(dict(location=dict(Library=root), mode="tracks", query="long form"),
                      dict(grouped=True))
    workspace = profile / "workspace-v1.json"
    results = {}
    app = launch(exe, profile, config)
    try:
        hwnd = wait_for(app)
        results["dpi"] = resize(hwnd, 1440, 900)
        wait_for(app, "Overture")
        controls = snapshot(hwnd, output, "grouped")
        headings = [c for c in controls if c["name"].startswith("Long Form,")]
        row = max(headings, key=lambda c: c["width"])
        assert sum(c["width"] == row["width"] for c in headings) == 1, headings
        x = row["x"] + row["width"] // 2
        release = [W.POINT(x, row["y"] + row["height"] * quarter // 4) for quarter in (1, 3)]
        disc1 = centers(controls, "Disc 1,")
        disc2 = centers(controls, "Disc 2,")
        divider = max((c for c in controls if c["name"].startswith("Disc 1,")), key=lambda c: c["width"])
        assert abs(row["height"] - 2 * divider["height"]) <= 1, (row, divider)
        assert abs(row["y"] + row["height"] - divider["y"]) <= 1, (row, divider)
        mouse(hwnd, 0x0200, release[0], 0)
        upper = verify_tint(hwnd, release, disc1[0], output, "upper-hover")
        mouse(hwnd, 0x0200, release[-1], 0)
        results["hover_rgb"] = verify_tint(hwnd, release, disc1[0], output, "hover")
        assert upper == results["hover_rgb"], (upper, results)
        right_click(hwnd, W.POINT(release[-1].x, release[-1].y))
        wait_for(app, "Open Release")
        menu = {c["name"] for c in snapshot(hwnd, output, "release-menu")}
        assert "Play Release" in menu and "Open Disc" not in menu and "Play Disc" not in menu, menu
        press(hwnd, 0x1B)
        mouse(hwnd, 0x0200, release[0], 0)
        mouse(hwnd, 0x0201, release[0], 1)
        mouse(hwnd, 0x0200, release[-1], 1)
        mouse(hwnd, 0x0202, release[-1], 0)
        mouse(hwnd, 0x0200, W.POINT(x, row["y"] - 6), 0)
        results["selected_rgb"] = verify_tint(hwnd, release, disc1[0], output, "selection")
        assert results["selected_rgb"][0] != upper[0], results
        press(hwnd, 0x28)
        press(hwnd, 0x0D)
        wait_for(app, "1, Overture, 3:06")
        capture(hwnd, output / "activated-cd1.png")
    finally:
        close(app)
    current = browser_states(workspace)[1]["current"]
    assert current["location"]["Album"]["id"] == cd1, current
    results["release_down_enter_cd1"] = True
    app = launch(exe, profile)
    try:
        hwnd, location = wait_for(app, "Location")
        history(hwnd, location)
        wait_for(app, "Overture")
        controls = snapshot(hwnd, output, "back")
        disc2 = centers(controls, "Disc 2,")
        assert disc2, controls
        right_click(hwnd, disc2[0])
        wait_for(app, "Open Disc")
        click(app, "Play Disc")
        wait_for(app, "Pause")
        controls = snapshot(hwnd, output, "playing")
        names = [c["name"] for c in controls]
        for prefix in ["Long Form,", "Disc 2,"]:
            assert any(n.startswith(prefix) and n.endswith("Now playing") for n in names), names
        assert not any(n.startswith("Disc 1,") and n.endswith("Now playing") for n in names)
        capture(hwnd, output / "playing-cd2.png")
        click_control(hwnd, centers(controls, "Disc 1,")[0])
    finally:
        close(app)
    state = browser_states(workspace)[1]["current"]
    assert state["bookmark"]["selected"] == {"Disc": {"Library": cd1}}, state
    queue = json.loads(workspace.read_text(encoding="utf-8"))["queue"]["queue"]
    titles = [entry["track"]["title"] for entry in queue["entries"]]
    assert titles == ["Return", "Second Movement", "Coda"], titles
    results.update(playing_release_and_cd2=True, cd1_inactive=True, cd2_queue=titles)
    app = launch(exe, profile)
    try:
        hwnd, _ = wait_for(app, "Overture")
        # Enter activates the restored selection before any row receives a click.
        press(hwnd, 0x0D)
        wait_for(app, "1, Overture, 3:06")
        results["restored_cd1_activation"] = True
        _, location = wait_for(app, "Location")
        history(hwnd, location)
        wait_for(app, "Overture")
        controls = snapshot(hwnd, output, "restored")
        click_control(hwnd, centers(controls, "Disc 1,")[0])
        press(hwnd, 0x26)
        press(hwnd, 0x0D)
        wait_for(app, "Add to Playlist")
    finally:
        close(app)
    state = browser_states(workspace)[1]["current"]
    assert state["location"]["Release"]["id"] == cd1, state
    results["cd1_up_enter_release"] = True

    # Exercise physical folder membership separately from the indexed disc lookup.
    folder = profile / "Presentation Library" / "Meridian Collective - Long Form"
    config = settings(dict(location=dict(Folder=str(folder)), mode="tracks", subfolders=True),
                      dict(grouped=True))
    app = launch(exe, profile, config)
    try:
        hwnd, _ = wait_for(app, "Overture")
        resize(hwnd, 1440, 900)
        controls = snapshot(hwnd, output, "folder")
        disc2 = centers(controls, "Disc 2,")
        assert disc2, controls
        right_click(hwnd, disc2[0])
        click(app, "Play Disc")
        wait_for(app, "Pause")
        controls = snapshot(hwnd, output, "folder-playing")
        for prefix in ["Long Form,", "Disc 2,"]:
            assert any(c["name"].startswith(prefix) and c["name"].endswith("Now playing")
                       for c in controls), controls
        assert not any(c["name"].startswith("Disc 1,") and c["name"].endswith("Now playing")
                       for c in controls)
        results["folder_playing_release_and_cd2"] = True
    finally:
        close(app)
    (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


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
