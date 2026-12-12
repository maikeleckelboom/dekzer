"""Qualify how an Artwork panel follows playback, keeps what the listener
examines, returns to the playing release and keeps a release, and the
now-playing cover's artwork actions, on a private Windows desktop.

The cover opens an Artwork panel that follows the paused release.
Turning to a booklet page keeps that page through the next track, Return to
Playing travels back to the front cover, and the chip keeps the release and
follows playback again. The cover's menu then shows the artwork in the full
window. A page being examined survives a restart.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time
import traceback

from capture_interface import control_rects, press
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import named_controls, resize, split
from private_desktop import run, verify_worker
from qualify_artwork_carousel import expect_position, find_states, write_scans
from qualify_identities import until
from qualify_music_browser import click, close, launch, right_click, tabs, wait_for
from qualify_spectrum import click_control, print_window
from ui_automation import MissingControl
from workspace_layout import LAYOUT_VERSION

# Page Down steps forward whichever way the panel's sequence runs.
VK_NEXT, VK_ESCAPE = 0x22, 0x1B


def artwork_states(profile):
    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    return [node["info"]["panel"].get("state", {}) for node in find_states(saved)
            if node.get("panel_name") == "dekzer.artwork"]


def constrained_layout(exe, profile, saved, output):
    # Exercise the existing player and an Artwork group down to its declared
    # minimum. Use the same examined release and paused CUE queue as the journey.
    browser, artwork = [next(n for n in find_states(saved) if n.get("panel_name") == name)
                        for name in ("dekzer.browser", "dekzer.artwork")]
    config = dict(saved, layout=dict(version=LAYOUT_VERSION, center=split(0, [810, 240], tabs(browser), tabs(artwork))))
    app = launch(exe, profile, config)
    samples = []
    try:
        hwnd = wait_for(app)
        wait_for(app, "Return to Playing")
        def geometry(width):
            rows = named_controls(hwnd)
            def transport(label):
                matches = [r for r in rows if r["name"] == label or
                           (label.endswith(" ") and r["name"].startswith(label))]
                return max(matches, key=lambda r: r["y"])

            buttons = [transport(label) for label in ("Shuffle ", "Previous", "Play", "Next", "Repeat ")]
            timeline = [transport(label) for label in ("Elapsed ", "Playback position", "Duration ")]
            master = [transport("Unmute")]
            for lane in (buttons + master, timeline + master):
                for a, b in zip(lane, lane[1:]):
                    assert a["width"] > 0 and a["x"] + a["width"] <= b["x"] + 1, (width, a, b)
            controls = buttons + timeline + master
            chip, menu = control_rects(hwnd, ["Return to Playing", "Artwork menu"])
            pane = next(r for r in rows if r["name"] == "Artwork" and r["kind"] == "Group")
            assert pane["x"] <= chip[0] and chip[0] + chip[2] <= menu[0] + 1, (width, chip, menu)
            assert menu[0] + menu[2] <= pane["x"] + pane["width"] + 1, (width, pane, menu)
            return dict(width=width, controls=controls, association=chip, menu=menu)

        for width in range(1200, 719, -8):
            resize(hwnd, width, 640, move=False)
            time.sleep(0.025)
            if width in (1200, 1000, 904, 896, 800, 720):
                samples.append(geometry(width))
        assert not try_rects(hwnd, "Start Slideshow")
        click(app, "Artwork menu")
        wait_for(app, "Start Slideshow", role="MenuItem")
        click(app, "Full Window", role="MenuItem")
        wait_for(app, "Exit Full Window")
        press(hwnd, VK_ESCAPE)
        print_window(hwnd).save(output / "constrained.png")
        resize(hwnd, 1200, 640)
        samples.append(geometry(1200))
    except BaseException:
        if app.poll() is None:
            (output / "constrained-controls.json").write_text(json.dumps(named_controls(hwnd), indent=2))
            print_window(hwnd).save(output / "constrained-failure.png")
        raise
    finally:
        close(app)
    return samples


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    library = profile / "Presentation Library"
    write_scans(library / "Live Set")
    current, prefs, _ = scenarios(root, albums, library)["release-cue"]
    member = str(albums["Live Set (CD1)"])
    app = launch(exe, profile, settings(current, prefs))
    result = {}
    try:
        hwnd = wait_for(app)
        result["dpi"] = resize(hwnd, 1320, 760)

        def scanned():
            report = subprocess.run([exe.with_name("dekzer-cli.exe"), "artwork-gallery", profile / "dekzer-library.sqlite3",
                                     member, "release"], text=True, capture_output=True)
            return report.returncode == 0

        until(scanned, timeout=60, message="completed startup collection scan")
        add, = control_rects(hwnd, ["Add to Playlist"])
        click(app, "Play", min_y=add[1])
        click(app, "Pause")
        wait_for(app, "Live Set · Paused")

        # 1. The cover opens a following Artwork tab in the central workspace.
        click(app, "Show playing artwork in panel")
        wait_for(app, "Following, keep this release", timeout=30)
        expect_position(hwnd, 1, "the following panel starts at the front cover")
        print_window(hwnd).save(output / "following.png")

        # 2. Turning to a page examines it, and the next track keeps it.
        _, image = wait_for(app, "Front cover, 1 of 4", role="Image")
        click_control(hwnd, image)
        press(hwnd, VK_NEXT)
        expect_position(hwnd, 2, "Page Down turns to the first booklet page")
        wait_for(app, "Return to Playing")
        click(app, "Show playing artwork in panel")
        wait_for(app, "Return to Playing")
        expect_position(hwnd, 2, "reopening the cover keeps the examined booklet page")
        click(app, "Next")
        click(app, "Pause")
        wait_for(app, "Play", role="Button")
        until(lambda: try_rects(hwnd, "Return to Playing"), timeout=4,
              message="the examined page survives the next track")
        expect_position(hwnd, 2, "the next track keeps the examined page")

        # 3. Return to Playing travels back to the front cover and follows.
        click(app, "Return to Playing")
        wait_for(app, "Following, keep this release")
        expect_position(hwnd, 1, "Return to Playing shows the front cover")

        # 4. The chip keeps the release, then follows playback again.
        click(app, "Following, keep this release")
        wait_for(app, "Pinned, follow playback")
        click(app, "Dekzer menu")
        click(app, "Undo Change Artwork Association")
        wait_for(app, "Following, keep this release")
        click(app, "Dekzer menu")
        click(app, "Redo Change Artwork Association")
        wait_for(app, "Pinned, follow playback")
        click(app, "Pinned, follow playback")
        wait_for(app, "Following, keep this release")

        # 5. The cover's menu shows the artwork in the full window. The
        # right-click helper turns its point into window coordinates in place.
        _, cover = wait_for(app, "Show playing artwork in panel")
        right_click(hwnd, cover)
        click(app, "Show Artwork in Full Window")
        wait_for(app, "Exit Full Window")
        print_window(hwnd).save(output / "full-window.png")
        press(hwnd, VK_ESCAPE)
        until(lambda: not try_rects(hwnd, "Exit Full Window"), timeout=4,
              message="Escape leaves the full-window view")

        wait_for(app, "Following, keep this release")

        # 6. A page being examined is kept across a restart.
        _, image = wait_for(app, "Front cover, 1 of 4", role="Image")
        click_control(hwnd, image)
        press(hwnd, VK_NEXT)
        press(hwnd, VK_NEXT)
        expect_position(hwnd, 3, "two steps turn to the second booklet page")
    except BaseException:
        if app.poll() is None and (hwnd := wait_for(app)):
            print_window(hwnd).save(output / "failure.png")
        raise
    finally:
        close(app)
    states = artwork_states(profile)
    exploring = [s["exploring"] for s in states if "exploring" in s]
    assert len(states) == 1 and exploring and exploring[0]["path"].endswith("booklet page 2.png"), states
    result["saved"] = states

    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    center = saved["layout"]["center"]
    assert any(n.get("panel_name") == "dekzer.artwork" for n in find_states(center))
    result["constrained"] = constrained_layout(exe, profile, saved, output)
    app = launch(exe, profile, saved)
    try:
        hwnd = wait_for(app)
        wait_for(app, "Return to Playing", timeout=30)
        expect_position(hwnd, 3, "the examined page returns after a restart")

        # Open and play another release in the browser. The independent panel
        # keeps its page until the listener explicitly returns to playback.
        click(app, "Artwork", role="Button")
        click(app, "Long Form · Front cover", timeout=30)
        click(app, "Artwork menu")
        click(app, "Go to Release")
        wait_for(app, "Artwork of Long Form")
        add, = control_rects(hwnd, ["Add to Playlist"])
        click(app, "Play", min_y=add[1])
        click(app, "Pause")
        wait_for(app, "Long Form · Paused")
        click(app, "Artwork", role="TabItem")
        expect_position(hwnd, 3, "playing a different release preserves the examined page")
        click(app, "Return to Playing")
        wait_for(app, "Following, keep this release")
        until(lambda: not try_rects(hwnd, "Booklet page 2, 3 of 4"), timeout=15,
              message="the previous release leaves the following panel")
        click(app, "Artwork menu")
        click(app, "Browse Release Artwork")
        wait_for(app, "Long Form · Front cover")
        result["cross_release_return"] = True
    except BaseException:
        if app.poll() is None and (hwnd := wait_for(app)):
            print_window(hwnd).save(output / "restart-failure.png")
        raise
    finally:
        close(app)
    (output / "result.json").write_text(json.dumps(result, indent=2))


def try_rects(hwnd, label):
    try:
        return control_rects(hwnd, [label])
    except MissingControl:
        return None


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
            (args.output / "failure.log").write_text(traceback.format_exc())
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe),
             str(args.test_exe), str(args.output), "--worker"], 300)
