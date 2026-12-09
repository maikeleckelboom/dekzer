"""Qualify Music Browser interactions in a silent, private Windows desktop.

The fixture uses a fresh indexed library and workspace. All input is sent
only to the window created by this run.
"""
import argparse
import ctypes as C
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from private_desktop import run, verify_worker
from qualify_spectrum import click_control, control_centers, find_window, screenshot
from ctypes import wintypes as W
from workspace_layout import LAYOUT_VERSION


def panel(name, identity, **state):
    return dict(panel_name="dekzer." + name, children=[], info=dict(panel=dict(id=identity, state=state)))


def tabs(*children):
    return dict(panel_name="TabPanel", children=children, info=dict(tabs=dict(active_index=0)))


def profile(root, width, mode="tracks", query=""):
    primary = tabs(panel("browser", 1, current=dict(location=dict(Library=root), mode=mode, query=query)))
    children = [tabs(panel("library", 2), panel("files", 3)), primary]
    sizes = [240, width]
    if width < 950:
        children.append(tabs(panel("browser", 4, current=dict(location="Liked", mode="tracks", query=""))))
        sizes.append(1000 - width)
    center = dict(panel_name="StackPanel", children=children, info=dict(stack=dict(axis=0, sizes=sizes)))
    return dict(layout=dict(version=LAYOUT_VERSION, center=center), workspace=dict(active=1), window=dict(close_to_tray=False))


def wait_for(process, label=None, min_y=None, timeout=12, *, min_x=None, role=None):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline and process.poll() is None:
        hwnd = find_window(process.pid)
        if hwnd and label is None:
            return hwnd
        if hwnd:
            try:
                return hwnd, control_centers(hwnd, [label], min_y=min_y, min_x=min_x, role=role)[0]
            except subprocess.CalledProcessError as exc:
                last_error = exc
        time.sleep(0.1)
    raise RuntimeError(f"Native window did not show {label!r}") from last_error


def wait_for_current(process, title, timeout=12):
    """Wait for the current Track's row, or its release's. A paused current row
    names its state after its title, unless a number column carries it."""
    deadline = time.monotonic() + timeout
    while True:
        for label in (title, f"{title} · Paused"):
            try:
                return wait_for(process, label, timeout=0.5)
            except RuntimeError:
                if time.monotonic() >= deadline:
                    raise


def click(process, label, **bounds):
    hwnd, point = wait_for(process, label, **bounds)
    click_control(hwnd, point)
    return hwnd


def choose_view(process, current, view, **bounds):
    """Open the toolbar's view picker, which names the current view, and choose `view`."""
    click(process, f"View: {current}", **bounds)
    time.sleep(0.2)
    return click(process, view, **bounds)


def close(process):
    hwnd = find_window(process.pid)
    if hwnd:
        C.windll.user32.PostMessageW(hwnd, 0x0010, 0, 0)
    try:
        process.wait(10)
    except subprocess.TimeoutExpired:
        process.terminate()
        process.wait(5)
        raise RuntimeError("Dekzer did not close and save the fixture workspace")


def register_fixture(exe, profile, folder):
    """Index the requested collection in the disposable profile before a waveform journey."""
    profile = profile.resolve(strict=True)
    personal = (Path(os.environ["LOCALAPPDATA"]) / "Dekzer").resolve()
    if profile == personal or personal in profile.parents:
        raise RuntimeError("Qualification requires an isolated profile")
    subprocess.run([exe, "--qualify-silent", "--index-fixture", folder.resolve(strict=True)],
                   env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile.resolve(strict=True))), check=True)


def launch(exe, output, settings=None, *, source=None):
    desktop = verify_worker()
    output = output.resolve(strict=True)
    personal = (Path(os.environ["LOCALAPPDATA"]) / "Dekzer").resolve()
    if output == personal or personal in output.parents:
        raise RuntimeError("Qualification requires an isolated profile")
    if settings is not None:
        (output / "workspace-v1.json").write_text(json.dumps(settings), encoding="utf-8")
    with (output / "native.log").open("ab") as log:
        log.write(f"Private desktop {desktop}, silent profile {output.name}\n".encode())
        log.flush()
        args = [exe, "--qualify-silent"]
        if source is not None:
            args.append(source)
        return subprocess.Popen(args, env=dict(os.environ, DEKZER_PROFILE_DIR=str(output)),
                                stdout=log, stderr=log)


def layout_regions(layout):
    """The main area and each sidebar dock of a saved layout."""
    return [layout["center"], *(layout[side]["panel"] for side in ("left_dock", "right_dock") if side in layout)]


def browser_states(profile_path):
    def walk(node):
        if node["panel_name"] == "dekzer.browser":
            yield node["info"]["panel"]
        for child in node["children"]:
            yield from walk(child)
    workspace = json.loads(profile_path.read_text(encoding="utf-8"))
    return {panel["id"]: panel["state"]
            for region in layout_regions(workspace["layout"]) for panel in walk(region)}


def history(hwnd, point, forward=False):
    """Press the mouse's Back or Forward button over `point` in a browser.
    The toolbar has no permanent history buttons."""
    target = W.POINT(point.x, point.y)
    C.windll.user32.ScreenToClient(hwnd, C.byref(target))
    position = (target.y << 16) | (target.x & 0xffff)
    button = (2 if forward else 1) << 16
    for message in (0x020B, 0x020C):
        C.windll.user32.SendMessageW(hwnd, message, button, position)


def right_click(hwnd, point):
    C.windll.user32.ScreenToClient(hwnd, C.byref(point))
    position = (point.y << 16) | (point.x & 0xffff)
    for message, keys in [(0x200, 0), (0x204, 2), (0x205, 0)]:
        C.windll.user32.SendMessageW(hwnd, message, keys, position)


def favorites_journey(exe, output):
    workspace_file = output / "workspace-v1.json"
    settings = profile(None, 1000)
    pane = settings["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
    title = dict(field="Title", width=405, pin="None")
    favorite = dict(field="Favorite", width=96, pin="Right")
    mixed = dict(columns=[title, dict(field="Artist", width=140, pin="None"), favorite], adaptive=False)
    pane["layouts"] = dict(disc=dict(columns=[title]), mixed=mixed, playlist=dict(columns=[title]))
    process = launch(exe, output, settings)
    try:
        hwnd, _ = wait_for(process, "Favorite")
        screenshot(hwnd, output / "favorite-header.png")
        click(process, "Favorites")
        wait_for(process, "Opening Notes")
        screenshot(hwnd, output / "favorites.png")
    finally:
        close(process)
    saved = browser_states(workspace_file)[1]
    assert saved["current"]["location"] == "Liked", saved["current"]
    assert saved["layouts"]["mixed"] == mixed, saved["layouts"]["mixed"]
    assert saved["layouts"]["favorites"]["columns"] == mixed["columns"][:-1]
    assert not saved["layouts"]["favorites"].get("hidden")

    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        selected = list(db.execute("SELECT t.id, t.title FROM likes l JOIN tracks t ON t.id = l.track_id ORDER BY t.id"))
        assert len(selected) == 2, selected
        ratings = list(db.execute("SELECT track_id, stars FROM ratings"))

    workspace = json.loads(workspace_file.read_text(encoding="utf-8"))
    def set_selection(node):
        if node["panel_name"] == "dekzer.browser":
            current = node["info"]["panel"]["state"]["current"]
            if current["location"] == "Liked":
                first = dict(Key=selected[0][0])
                current["bookmark"] = dict(marked=dict(
                    anchor=first, cursor=first, marked=[dict(Key=key) for key, _ in selected]))
        for child in node["children"]:
            set_selection(child)
    set_selection(workspace["layout"]["center"])
    process = launch(exe, output, workspace)
    try:
        hwnd, point = wait_for(process, selected[0][1])
        right_click(hwnd, point)
        click(process, "Remove from Favorites")
        wait_for(process, "No favorites yet. Add a track from its menu or with Alt+L.")
        click(process, "Tracks")
        wait_for(process, "Favorite")
    finally:
        close(process)

    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        assert not list(db.execute("SELECT track_id FROM likes"))
        assert list(db.execute("SELECT track_id, stars FROM ratings")) == ratings
    assert browser_states(workspace_file)[1]["layouts"]["mixed"] == mixed


def toolbar_geometry(hwnd):
    script = r"""
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$ErrorActionPreference = 'Stop'
$root = [Windows.Automation.AutomationElement]::FromHandle([IntPtr][long]$env:DEKZER_RESIZE_WINDOW)
foreach ($label in @("Location", "Earlier locations", "Filter this view")) {
    $match = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $label)
    foreach ($entry in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $match)) {
        # The local filter input has the same accessible name as its toolbar button.
        if ($label -eq "Filter this view" -and $entry.Current.ControlType -ne [Windows.Automation.ControlType]::Button) { continue }
        $bounds = $entry.Current.BoundingRectangle
        if ($bounds.Width -gt 0 -and $bounds.Height -gt 0) {
            "{0}|{1}|{2}" -f $label, [int]$bounds.X, [int]$bounds.Width
        }
    }
}
"""
    probe = subprocess.run(
        ["powershell", "-NoProfile", "-Command", script],
        env=dict(os.environ, DEKZER_RESIZE_WINDOW=str(hwnd)),
        creationflags=subprocess.CREATE_NO_WINDOW, timeout=15, text=True, capture_output=True,
    )
    if probe.returncode:
        raise RuntimeError(probe.stderr.strip())
    entries = [line.split("|") for line in probe.stdout.splitlines()]
    # Both browser toolbars share this row. Assign disclosures and filters
    # to the location on their left, before the next browser's location.
    locations = sorted((int(x), int(width)) for name, x, width in entries if name == "Location")
    assert len(locations) == 2, entries
    result = []
    for (left, width), right in zip(locations, [locations[1][0], float("inf")]):
        inside = [(name, int(w)) for name, x, w in entries if left <= int(x) < right]
        result.append(dict(address_width=width,
                           earlier_locations=any(name == "Earlier locations" for name, _ in inside),
                           filter_width=max((w for name, w in inside if name == "Filter this view"), default=0)))
    return result


def resize_journey(exe, output, root):
    settings = profile(root, 510)
    center = settings["layout"]["center"]
    primary, sibling = center["children"][1:]
    primary["children"][0]["info"]["panel"]["state"]["current"].update(location="Liked", query="Opening")
    sibling["children"][0]["info"]["panel"]["state"]["current"]["location"] = {"Library": root}
    center["children"][1:] = [sibling, primary]
    center["info"]["stack"]["sizes"] = [240, 490, 510]
    process = launch(exe, output, settings)
    try:
        hwnd, _ = wait_for(process, "Opening Notes")
        rect = W.RECT()
        assert C.windll.user32.GetWindowRect(hwnd, C.byref(rect))
        scale = C.windll.user32.GetDpiForWindow(hwnd) / 96
        height = rect.bottom - rect.top
        states = []
        for width in range(1240, 749, -35):
            assert C.windll.user32.SetWindowPos(hwnd, 0, 0, 0, round(width * scale), height, 0x414)
            # Let the native size notification reach the dock and the UIA tree.
            time.sleep(0.12)
            collection, favorites = toolbar_geometry(hwnd)
            states.append(dict(window_width=width, collection=collection, favorites=favorites))
            if width in (1100, 1065, 1030):
                screenshot(hwnd, output / f"favorites-resize-{width}.png")
        for key in ("collection", "favorites"):
            widths = [s[key]["address_width"] for s in states]
            assert all(after <= before + 1 for before, after in zip(widths, widths[1:])), states
            filters = {s[key]["filter_width"] for s in states}
            # UIA rounds the two edges separately at fractional display scales.
            assert min(filters) > 0 and max(filters) - min(filters) <= 1, states
        # At a legal browser width the short Tracks / Favorites trail fits.
        # The longer collection trail still crosses the ancestor-overflow threshold.
        assert not any(s["favorites"]["earlier_locations"] for s in states), states
        folded = [s["collection"]["earlier_locations"] for s in states]
        assert any(folded) and not all(folded) and folded == sorted(folded), states
        (output / "live-resize.json").write_text(json.dumps(states, indent=2), encoding="utf-8")
    finally:
        close(process)
    assert browser_states(output / "workspace-v1.json")[1]["current"]["query"] == "Opening"


def offline_reveal(exe, output, root, saved_queue):
    workspace = output / "workspace-v1.json"
    settings = profile(root, 1000)
    settings["queue"] = saved_queue
    queue = saved_queue["queue"]
    track = queue["entries"][queue["current"]]["track"]
    process = launch(exe, output, settings)
    try:
        click(process, "Now Playing actions")
        click(process, "Show in Files", role="MenuItem")
        wait_for(process, Path(track["source"]).parent.name)
    finally:
        close(process)
    current = browser_states(workspace)[1]["current"]
    assert current["location"] == {"Folder": str(Path(track["source"]).parent)}, current
    assert current["bookmark"]["selected"]["Track"][1]["number"] == track["cue"]["number"], current

    # Only the real directory produced by this invocation's fixture may be moved.
    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        source = Path(db.execute("SELECT path FROM roots WHERE id=?", (root,)).fetchone()[0]).resolve(strict=True)
    assert source.parent == output.resolve() and source.name == "Reference Library", source
    unmounted = output / "temporarily-unmounted"
    source.rename(unmounted)
    sheet = Path(track["cue"]["sheet"])
    hidden_sheet = sheet.with_suffix(".cue.offline")
    audio = Path(track["source"])
    hidden_audio = audio.with_suffix(".audio.offline")
    assert source in sheet.parents and source in audio.parents
    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        generation, = db.execute("SELECT generation FROM roots WHERE id=?", (root,)).fetchone()
        try:
            process = launch(exe, output, settings)
            try:
                def show_files():
                    click(process, "Now Playing actions")
                    click(process, "Show in Files", role="MenuItem")

                def unavailable(name):
                    show_files()
                    hwnd, dismiss = wait_for(process, "Close", min_y=200)
                    screenshot(hwnd, output / name)
                    click_control(hwnd, dismiss)

                unavailable("offline-source-notice.png")
                click(process, "Now Playing actions")
                click(process, "Show in Library", role="MenuItem")
                wait_for_current(process, track["title"])

                # Keep the same process and its cached offline status throughout.
                unmounted.rename(source)
                sheet.rename(hidden_sheet)
                try:
                    assert audio.is_file()
                    unavailable("offline-cue-notice.png")
                finally:
                    hidden_sheet.rename(sheet)
                audio.rename(hidden_audio)
                try:
                    assert sheet.is_file()
                    unavailable("offline-audio-notice.png")
                finally:
                    hidden_audio.rename(audio)
                show_files()
                hwnd, _ = wait_for(process, Path(track["source"]).parent.name)
                screenshot(hwnd, output / "reconnected-source.png")
            finally:
                close(process)
            current = browser_states(workspace)[1]["current"]
            assert current["location"] == {"Folder": str(audio.parent)}, current
            assert current["bookmark"]["selected"]["Track"][1]["number"] == track["cue"]["number"], current
            after = json.loads(workspace.read_text(encoding="utf-8"))["queue"]["queue"]
            assert after["entries"] == queue["entries"] and after["current"] == queue["current"]
            assert db.execute("SELECT generation FROM roots WHERE id=?", (root,)).fetchone() == (generation,)
        finally:
            if unmounted.exists():
                unmounted.rename(source)


def paged_release_reveal(exe, output, root, saved_queue, expected_key):
    # A disconnected collection keeps its indexed rows without scheduling a scan.
    folder = str(output / "unmounted-fixture")
    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        collection = db.execute("INSERT INTO roots(path,path_key,name,added_at) VALUES(?,?,?,1)",
                                (folder, folder.lower(), "Offline shelf fixture")).lastrowid
        for n in range(900):
            name = f"000 Live Set {n:04}"
            path = str(Path(folder) / (name + ".wav"))
            source = db.execute("INSERT INTO files(path,path_key,name,kind,root_id,size,modified) VALUES(?,?,?,0,?,100,1)",
                                (path, path.lower(), name, collection)).lastrowid
            album = db.execute("INSERT INTO discs(key,root_id,title,folder,sort_key,is_release) VALUES(?,?,?,?,?,1)",
                               (path, collection, name, folder, name.lower())).lastrowid
            db.execute("""INSERT INTO tracks(anchor,part,source,root_id,disc_id,title,artist,album,format,
                       title_key,artist_key,album_key,search,added_at)
                       VALUES(?,0,?,?,?,?,'',?,'WAV',?,'',?,?,1)""",
                       (source, source, collection, album, name, name, name.lower(), name.lower(), name.lower()))
    settings = profile(root, 1000)
    current = settings["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]["current"]
    current.update(location="Releases", sort=["Title", False], query="Live")
    settings["queue"] = saved_queue
    process = launch(exe, output, settings)
    try:
        hwnd, _ = wait_for(process, "000 Live Set 0000")
        click(process, "Go to Playing Track")
        wait_for_current(process, "Live Set")
        screenshot(hwnd, output / "paged-release-reveal.png")
    finally:
        close(process)
    workspace = output / "workspace-v1.json"
    shown = browser_states(workspace)[1]["current"]
    assert shown["location"] == "Releases" and shown["query"] == "Live", shown
    assert shown["bookmark"]["selected"] == expected_key, shown
    assert shown["bookmark"]["viewport"]["scroll"] > 900, shown
    after = json.loads(workspace.read_text(encoding="utf-8"))["queue"]["queue"]
    before = saved_queue["queue"]
    assert after["entries"] == before["entries"] and after["current"] == before["current"]


def journey(exe, test_exe, output):
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run([test_exe, "--ignored", "--exact", "browse::browser::tree::tests::seed_music_browser_qualification"],
                   env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(output)), check=True)
    root = int((output / "reference-root.txt").read_text(encoding="ascii"))
    settings = profile(root, 1000)
    browser = settings["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
    browser["prefs"] = dict(mode="tracks", local_collections=[root])
    browser["current"]["subfolders"] = False
    process = launch(exe, output, settings)
    try:
        hwnd, _ = wait_for(process, "Browse Collections")
        wait_for(process, "Browse Playlists")
        wait_for(process, "View: Tracks")
        screenshot(hwnd, output / "library-sidebar.png")

        _, sidebar = wait_for(process, "Browse Collections")
        choose_view(process, "Tracks", "Releases", min_x=sidebar.x + 180)
        wait_for(process, "Release")
        time.sleep(0.25)
        screenshot(hwnd, output / "releases.png")

        choose_view(process, "Releases", "Tree")
        click(process, "Expand Live Set")
        click(process, "Expand Live Set")
        click(process, "Expand Disc 1")
        wait_for(process, "Collapse Disc 1")
        time.sleep(0.25)
        screenshot(hwnd, output / "expanded-tree.png")
        click(process, "Collapse Disc 1")
        wait_for(process, "Expand Disc 1")
        click(process, "Expand Disc 1")
        wait_for(process, "Collapse Disc 1")
    finally:
        close(process)

    saved = browser_states(output / "workspace-v1.json")[1]
    assert saved["current"]["location"] == {"Library": root}
    assert "subfolders" not in saved["current"] and "local_collections" not in saved["prefs"]
    assert saved["current"]["mode"] == "tree"
    expanded = saved["current"]["tree_expanded"]
    assert len(expanded) == 3, expanded
    assert not saved.get("back") and not saved.get("forward"), "Expanding a branch changed navigation history"

    process = launch(exe, output)
    try:
        hwnd, _ = wait_for(process, "Collapse Disc 1")
        screenshot(hwnd, output / "restored-tree.png")
        hwnd, disc = wait_for(process, "Disc 1")
        click_control(hwnd, disc)
        click_control(hwnd, disc)
        wait_for(process, "Track list")
        hwnd, location = wait_for(process, "Location")
        history(hwnd, location)
        wait_for(process, "Collapse Disc 1")
        history(hwnd, location, forward=True)
        wait_for(process, "Track list")
        history(hwnd, location)
        wait_for(process, "Collapse Disc 1")
        hwnd, chapter = wait_for(process, "Chapter 01")
        click_control(hwnd, chapter)
        click_control(hwnd, chapter)
        wait_for(process, "Pause")
        # The Library's Releases destination, so the reveal leaves Library 1.
        click(process, "Releases")
        wait_for(process, "Release")
        click(process, "Go to Playing Track")
        wait_for(process, "Pause")
        screenshot(hwnd, output / "reveal-release.png")
    finally:
        close(process)

    previous = browser_states(output / "workspace-v1.json")[1]["current"]
    assert previous["location"] == "Releases", previous
    assert "Release" in previous["bookmark"]["selected"], previous
    saved_queue = json.loads((output / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]
    queue = saved_queue["queue"]
    playing = queue["entries"][queue["current"]]["track"]
    chapter = playing["cue"]
    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        target_id, = db.execute(
            """SELECT t.id FROM tracks t JOIN files a ON a.id = t.anchor
               JOIN files s ON s.id = t.source WHERE a.path_key = ? AND s.path_key = ?
               AND t.part = ? AND t.start_tick = ? AND t.end_tick IS ? AND t.present""",
            (os.path.normpath(chapter["sheet"]).lower(), os.path.normpath(playing["source"]).lower(),
             chapter["number"], chapter["start_tick"], chapter.get("end_tick")),
        ).fetchone()
    tree = profile(root, 1000, "tree", "hide all recordings")
    tree["queue"] = saved_queue
    process = launch(exe, output, tree)
    try:
        hwnd = click(process, "Go to Playing Track")
        wait_for_current(process, playing["title"])
        screenshot(hwnd, output / "reveal-tree.png")
    finally:
        close(process)
    restored = browser_states(output / "workspace-v1.json")[1]
    assert restored["current"]["location"] == {"Library": root}, restored
    assert restored["current"]["mode"] == "tree" and not restored["current"].get("query"), restored
    assert restored["current"]["bookmark"]["selected"]["Tree"] == {"IndexedTrack": target_id}, restored
    assert restored["back"][-1]["query"] == "hide all recordings", restored
    after = json.loads((output / "workspace-v1.json").read_text(encoding="utf-8"))["queue"]["queue"]
    assert after["entries"] == queue["entries"] and after["current"] == queue["current"]

    for name, width, label, query in [
        ("wide", 760, "View: Releases", ""),
        ("medium", 505, "View: Releases", ""),
        ("narrow", 375, "View: Releases", ""),
        ("filtered-narrow", 418, "View: Releases", "Chapter 02"),
        ("extreme", 240, "Panel menu", "Chapter 02"),
    ]:
        process = launch(exe, output, profile(root, width, "releases", query))
        try:
            hwnd, _ = wait_for(process, label)
            screenshot(hwnd, output / f"toolbar-{name}.png")
        finally:
            close(process)
        saved = browser_states(output / "workspace-v1.json")
        assert saved[1]["current"]["mode"] == "releases"
        assert saved[1]["current"]["query"] == query
        assert saved[4]["current"]["location"] == "Liked"
        assert saved[4]["current"]["mode"] == "tracks"
    offline_reveal(exe, output, root, saved_queue)
    paged_release_reveal(exe, output, root, saved_queue, previous["bookmark"]["selected"])
    resize_journey(exe, output, root)
    favorites_journey(exe, output)
    (output / "result.json").write_text(json.dumps(dict(expanded_nodes=len(expanded),
        route_preserved=True, restart_restored=True, back_forward_restored=True, playback_continued=True,
        reveal_release=True, off_page_release_with_matching_filter=900, offline_reveal=True,
        reconnect_without_rescan=True, audio_and_cue_required=True,
        reveal_tree_clears_filter_with_history=True,
        independent_splits=True, responsive_cases=5,
        favorites_column_suppressed=True, multi_remove_preserved_ratings=True, live_resize=True), indent=2), encoding="utf-8")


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
             str(args.output), "--worker"], 225)
