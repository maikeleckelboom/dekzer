"""Qualify the Library sidebar sections in a silent, private Windows desktop.

The fixture uses a fresh indexed library and workspace. All input is sent
only to the window created by this run.
"""
import argparse
import ctypes as C
import json
import os
import sqlite3
from pathlib import Path
import sys
import time
import traceback

from capture_interface import control_rects, modified_key, press
from capture_reference_workspaces import drag, named_controls
from libtest import run_one
from qualify_settings import type_text, wait
from qualify_music_browser import right_click
from private_desktop import run
from qualify_music_browser import browser_states, close, launch, layout_regions, profile, wait_for
from qualify_spectrum import click_control, control_centers, find_window, print_window, screenshot
from ui_automation import MissingControl
from ctypes import wintypes as W


def library_state(profile_path):
    def walk(node):
        if node["panel_name"] == "dekzer.library":
            yield node["info"]["panel"]["state"]
        for child in node["children"]:
            yield from walk(child)
    workspace = json.loads(profile_path.read_text(encoding="utf-8"))
    return next(state for region in layout_regions(workspace["layout"]) for state in walk(region))


def organization(profile):
    with sqlite3.connect((profile / "dekzer-library.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
        return json.loads(db.execute("SELECT arrangement FROM personal_organization WHERE id=1").fetchone()[0])


def present(process, label):
    hwnd = find_window(process.pid)
    try:
        control_centers(hwnd, [label])
        return True
    except MissingControl:
        return False


def hover(hwnd, target):
    p = W.POINT(target.x, target.y)
    C.windll.user32.ScreenToClient(hwnd, C.byref(p))
    C.windll.user32.SendMessageW(hwnd, 0x200, 0, (p.y << 16) | (p.x & 0xffff))


def press_revealed(process, label, *, outer_edge=False):
    """An open section shows its disclosure under the pointer: hover, then press."""
    hwnd, target = wait_for(process, label)
    if label.startswith("Browse "):
        click_control(hwnd, target)
        return hwnd

    # The slot can move after a section collapses. Resolve the bounds before
    # hovering so a slow UI Automation query cannot outlive the painted glyph.
    def revealed():
        nonlocal target
        left, top, width, height = control_rects(hwnd, [label])[0]
        center = W.POINT(left + width // 2, top + height // 2)
        # UI Automation rounds the center and the rectangle independently.
        stable = abs(target.x - center.x) <= 1 and abs(target.y - center.y) <= 1
        target = center
        if not stable:
            return None
        point = W.POINT(left + width - 3, center.y) if outer_edge else center
        frame = W.RECT()
        if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
            C.windll.user32.GetWindowRect(hwnd, C.byref(frame))
        x, y = center.x - frame.left, center.y - frame.top
        radius = round(6 * C.windll.user32.GetDpiForWindow(hwnd) / 96)

        def painted():
            # GPUI suppresses repeated mouse moves at the same position.
            # Approach the target inside its slot and click only once visible.
            hover(hwnd, W.POINT(center.x - 2, center.y))
            hover(hwnd, point)
            icon = print_window(hwnd).crop((x - radius, y - radius, x + radius, y + radius))
            low, high = icon.convert("L").getextrema()
            return high - low > 40

        return point if wait(painted, timeout=0.6) else None

    target = wait(revealed)
    assert target is not None, label
    click_control(hwnd, target)
    return hwnd


def location(output):
    return browser_states(output / "workspace-v1.json")[1]["current"]["location"]


def journey(exe, test_exe, output):
    output.mkdir(parents=True, exist_ok=False)
    run_one(test_exe, "browse::browser::tree::tests::seed_music_browser_qualification",
            env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(output)))
    root = int((output / "reference-root.txt").read_text(encoding="ascii"))
    results = {}
    process = launch(exe, output, profile(root, 1000))
    try:
        hwnd, heading = wait_for(process, "Browse Collections")
        wait_for(process, "Collapse Playlists")
        time.sleep(0.3)
        screenshot(hwnd, output / "sidebar.png")
        dpi = C.windll.user32.GetDpiForWindow(hwnd)
        # The heading, disclosure and add button have independent hit areas.
        hwnd, chevron = wait_for(process, "Collapse Collections")
        collections, toggle, folder, playlists, playlist_toggle, playlist = control_rects(
            hwnd, ["Browse Collections", "Collapse Collections", "Add Music Folder…",
                   "Browse Playlists", "Collapse Playlists", "New Playlist"]
        )
        for row, disclosure, add in [(collections, toggle, folder), (playlists, playlist_toggle, playlist)]:
            assert disclosure[1] == add[1], (disclosure, add)
            # Allow for rounding when reading integer screen coordinates.
            for rect in (disclosure, add):
                assert all(abs(edge - 20 * dpi / 96) <= 1 for edge in rect[2:]), rect
            # The add button ends 8 px inside the heading: its 7 px padding
            # and the border reserved for the focus outline.
            right_inset = row[0] + row[2] - add[0] - add[2]
            assert abs(right_inset - 8 * dpi / 96) <= 1, (row, add)
            assert add[0] - disclosure[0] - disclosure[2] >= 6 * dpi / 96 - 1
        # Disclosures follow their titles; the add buttons share the trailing edge.
        assert folder[0] == playlist[0], (folder, playlist)
        empty = W.POINT((toggle[0] + toggle[2] + folder[0]) // 2, heading.y)
        assert toggle[0] + toggle[2] <= empty.x < folder[0]
        hover(hwnd, empty)
        time.sleep(0.25)
        screenshot(hwnd, output / "heading-hover.png")
        hover(hwnd, chevron)
        time.sleep(0.25)
        screenshot(hwnd, output / "chevron-hover.png")

        # Start playback, then open an overview: the section stays expanded.
        chapter = wait_for(process, "Chapter 01")[1]
        click_control(hwnd, chapter)
        click_control(hwnd, chapter)
        wait_for(process, "Pause")
        # A focused panel icon owns Space while the transport shortcut is live.
        control_rects(hwnd, ["Filter this view"], focus=True)
        press(hwnd, 0x20)
        wait_for(process, "Clear and close filter")
        assert present(process, "Pause"), "Activating Filter paused playback"
        press(hwnd, 0x1B)
        # Reveal the heading and use its current bounds after the filter closes.
        press_revealed(process, "Browse Collections")
        wait_for(process, "Locations for Collections")
        wait_for(process, "Collapse Collections")
        time.sleep(0.4)
        screenshot(hwnd, output / "overview-selected.png")
        assert present(process, "Pause"), "Opening an overview interrupted playback"

        # The outer padding of the playlist button creates a playlist while
        # the Collections overview stays open. Escape finishes the name edit.
        press_revealed(process, "New Playlist", outer_edge=True)
        wait_for(process, "Playlist name")
        press(hwnd, 0x1B)

        # The chevron collapses without navigating or stopping playback.
        press_revealed(process, "Collapse Collections")
        wait_for(process, "Expand Collections")
        assert present(process, "Pause"), "Collapsing interrupted playback"
        press_revealed(process, "Collapse Playlists")
        wait_for(process, "Expand Playlists")
        assert not present(process, "Evening Session"), "A collapsed section kept its rows"
        time.sleep(0.3)
        screenshot(hwnd, output / "collapsed.png")
    finally:
        close(process)
    saved = library_state(output / "workspace-v1.json")
    assert saved.get("collections_closed") and saved.get("playlists_closed"), saved
    assert location(output) == "Collections", location(output)
    browser = browser_states(output / "workspace-v1.json")[1]
    results["history_after_collapse"] = len(browser.get("back", []))

    # Restart restores both sections.
    process = launch(exe, output)
    try:
        hwnd, _ = wait_for(process, "Expand Collections")
        wait_for(process, "Expand Playlists")
        time.sleep(0.3)
        screenshot(hwnd, output / "restored.png")
        click_control(hwnd, wait_for(process, "Expand Collections")[1])
        wait_for(process, "Collapse Collections")
        hwnd, heading = wait_for(process, "Browse Collections")
        click_control(hwnd, wait_for(process, "Expand Playlists")[1])
        wait_for(process, "Collapse Playlists")
        # With the pointer away from the sidebar, a focused disclosure of an
        # open section is operated by Space and Enter, as clicking always
        # could before the pointer revealed it.
        hwnd, far = wait_for(process, "Filter this view")
        hover(hwnd, far)
        for before, after, key in (("Collapse Playlists", "Expand Playlists", 0x20),
                                   ("Expand Playlists", "Collapse Playlists", 0x0D)):
            control_rects(hwnd, [before], focus=True)
            press(hwnd, key)
            wait_for(process, after)
        # The add button takes keyboard focus while hidden from the pointer.
        control_rects(hwnd, ["Add Music Folder…"], focus=True)
        # A selected child is distinct from a selected overview.
        click_control(hwnd, wait_for(process, "Reference Library", min_y=heading.y)[1])
        time.sleep(0.4)
        screenshot(hwnd, output / "child-selected.png")

        def move_row(source, target, place, min_y=None):
            """Drop `source` in the half of `target` that places it `before`
            or `after` it, where the insertion line shows."""
            start = wait_for(process, source, min_y=min_y)[1]
            x, y, width, height = control_rects(hwnd, [target], min_y=min_y)[0]
            fraction = 1 if place == "before" else 3
            end = W.POINT(x + width // 2, y + height * fraction // 4)
            path = [W.POINT(start.x + (end.x-start.x)*i//16, start.y + (end.y-start.y)*i//16)
                    for i in range(1,17)]
            def insertion(index, _):
                if index == len(path) - 1:
                    screenshot(hwnd, output / f"insert-{place}-{target.lower().replace(' ', '-')}.png")
            drag(hwnd, start, path, step=insertion)

        # Both registered roots are fixtures. The catalog ID stays the same as
        # its row and the active breadcrumb acquire the new display name.
        target = wait_for(process, "Reference Library", min_y=heading.y)[1]
        right_click(hwnd, target)
        click_control(hwnd, wait_for(process, "Rename")[1])
        wait_for(process, "Collection name")
        modified_key(hwnd, 0x11, 0x41)
        type_text(hwnd, "Studio archive")
        press(hwnd, 0x0D)
        wait_for(process, "Locations for Studio archive")
        move_row("Studio archive", "Imported", "before")
        playlist_header = next(r for r in named_controls(hwnd) if r["name"] == "Browse Playlists")
        move_row("Evening Session", "New Playlist", "after",
                 min_y=playlist_header["y"] + playlist_header["height"])
        move_row("Browse Playlists", "Browse Collections", "before")
        assert wait(lambda: library_state(output / "workspace-v1.json").get("playlists_first"))
        ordered = organization(output)
        assert ordered["collections"][0] == root and len(ordered["order"]) == 2, ordered
        screenshot(hwnd, output / "organized.png")
    finally:
        close(process)
    saved = library_state(output / "workspace-v1.json")
    assert not saved.get("collections_closed") and not saved.get("playlists_closed"), saved
    assert location(output) == {"Library": root}, location(output)
    process = launch(exe, output)
    try:
        hwnd, _ = wait_for(process, "Locations for Studio archive")
        names = named_controls(hwnd)
        def y(label):
            return next(c["y"] for c in names if c["name"] == label and c["kind"] == "Button")
        assert y("Browse Playlists") < y("Browse Collections") < y("Studio archive") < y("Imported")
        playlist_rows = [r for r in names if r["kind"] == "Button" and
                         y("Browse Playlists") < r["y"] < y("Browse Collections") and r["height"] > dpi / 3]
        assert [r["name"] for r in sorted(playlist_rows, key=lambda r:r["y"])] == ["New Playlist", "Evening Session"]
        assert (output / "Reference Library").is_dir()
    finally:
        close(process)
    results.update(folders(exe, output))
    results.update(pins_and_collapsed_create(exe, output))
    results.update(collection_alias_and_order=True, group_order=True, playlist_order=True, collapse_persisted=True, overview_without_toggle=True, playback_continued=True,
                   keyboard_disclosure=True)
    (output / "result.json").write_text(json.dumps(results, indent=2), encoding="utf-8")


def folders(exe, output):
    """A folder takes a dropped playlist, closes over it across a restart, and
    hands it back to the top level when removed."""
    process = launch(exe, output)
    try:
        hwnd, header = wait_for(process, "Browse Playlists")
        right_click(hwnd, header)
        click_control(hwnd, wait_for(process, "New Folder")[1])
        wait_for(process, "Folder name")
        modified_key(hwnd, 0x11, 0x41)
        type_text(hwnd, "Sets")
        press(hwnd, 0x0D)
        hwnd, folder = wait_for(process, "Sets")
        start = wait_for(process, "Evening Session")[1]
        x, y, width, height = control_rects(hwnd, ["Sets"])[0]
        end = W.POINT(x + width // 2, y + height // 2)
        path = [W.POINT(start.x + (end.x-start.x)*i//16, start.y + (end.y-start.y)*i//16)
                for i in range(1, 17)]
        def into(index, _):
            if index == len(path) - 1:
                screenshot(hwnd, output / "folder-drop.png")
        drag(hwnd, start, path, step=into)
        assert wait(lambda: organization(output).get("homes"))
        time.sleep(0.3)
        screenshot(hwnd, output / "folder-open.png")
        names = named_controls(hwnd)
        def text_x(label):
            return next(c for c in names if c["name"] == label and c["kind"] == "Button")
        # The held playlist sits beneath its folder.
        assert text_x("Evening Session")["y"] > text_x("Sets")["y"]
        click_control(hwnd, wait_for(process, "Sets")[1])
        assert wait(lambda: not present(process, "Evening Session"))
        screenshot(hwnd, output / "folder-closed.png")
    finally:
        close(process)
    state = library_state(output / "workspace-v1.json")
    (folder,) = organization(output)["folders"]
    assert folder["name"] == "Sets" and state["folders_closed"] == [folder["id"]], state
    assert list(organization(output)["homes"].values()) == [folder["id"]], state

    process = launch(exe, output)
    try:
        hwnd, target = wait_for(process, "Sets")
        assert not present(process, "Evening Session"), "A closed folder reopened on restart"
        # The keyboard opens a folder: Right expands it in place.
        control_rects(hwnd, ["Sets"], focus=True)
        press(hwnd, 0x27)
        wait_for(process, "Evening Session")
        right_click(hwnd, wait_for(process, "Sets")[1])
        click_control(hwnd, wait_for(process, "Remove Folder")[1])
        assert wait(lambda: not present(process, "Sets"))
        wait_for(process, "Evening Session")
        screenshot(hwnd, output / "folder-removed.png")
    finally:
        close(process)
    state = organization(output)
    assert not state.get("folders") and not state.get("homes"), state
    return dict(folder_drop=True, folder_closed_restored=True, folder_removed_keeps_playlists=True)


def pins_and_collapsed_create(exe, output):
    app = launch(exe, output)
    try:
        hwnd = press_revealed(app, "Collapse Playlists")
        wait_for(app, "Expand Playlists")
        press_revealed(app, "New Playlist")
        wait_for(app, "Playlist name")
        modified_key(hwnd, 0x11, ord("A"))
        type_text(hwnd, "After Hours")
        press(hwnd, 0x0D)
        wait_for(app, "After Hours")
        for source in ("After Hours", "Studio archive"):
            right_click(hwnd, wait_for(app, source)[1])
            click_control(hwnd, wait_for(app, "Pin to Library")[1])
            wait_for(app, "Pinned " + source)
        right_click(hwnd, wait_for(app, "Pinned Studio archive")[1])
        click_control(hwnd, wait_for(app, "Move Up")[1])
        def names():
            return [p["name"] for p in organization(output)["pins"]]
        assert wait(lambda: names() == ["Studio archive", "After Hours"])
        click_control(hwnd, wait_for(app, "Dekzer menu")[1])
        click_control(hwnd, wait_for(app, "Undo Reorder Sidebar")[1])
        assert wait(lambda: names() == ["After Hours", "Studio archive"])
        screenshot(hwnd, output / "pinned.png")
    finally:
        close(app)
    # A different presentation of the same catalog has its own layout and
    # restores exactly the same ordered pins.
    app = launch(exe, output, profile(None, 1000))
    try:
        hwnd, _ = wait_for(app, "Pinned After Hours")
        wait_for(app, "Pinned Studio archive")
    finally:
        close(app)
    fixture = output / "Reference Library"
    disconnected = output / "Disconnected"
    fixture.rename(disconnected)
    try:
        app = launch(exe, output)
        try:
            hwnd = wait_for(app)
            wait_for(app, "Pinned Studio archive, Offline", role="Button")
            right_click(hwnd, wait_for(app, "Studio archive", role="Button")[1])
            click_control(hwnd, wait_for(app, "Remove from Library…", role="MenuItem")[1])
            click_control(hwnd, wait_for(app, "Remove from Library", role="Button")[1])
            wait_for(app, "Pinned Studio archive, Removed", role="Button")
            click_control(hwnd, wait_for(app, "Dekzer menu")[1])
            undo = next(r["name"] for r in named_controls(hwnd) if r["name"].startswith("Undo Remove"))
            click_control(hwnd, wait_for(app, undo)[1])
            wait_for(app, "Pinned Studio archive, Offline", role="Button")
        finally:
            close(app)
    finally:
        disconnected.rename(fixture)
    app = launch(exe, output)
    try:
        wait_for(app, "Pinned Studio archive", role="Button")
    finally:
        close(app)
    return dict(collapsed_create=True, pin_undo=True, pins_across_workspaces=True,
                offline_removed_and_restored=True)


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
            (output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 240)
