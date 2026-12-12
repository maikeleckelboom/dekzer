"""Exercise release-page scrolling, the disc navigator, Favorite disclosure and the artwork reader on a private desktop."""
import argparse
from contextlib import closing
import ctypes as C
from ctypes import wintypes as W
from itertools import cycle
import json
from pathlib import Path
import sqlite3
import sys
import threading
import traceback

from capture_interface import accessibility, control_rects, held_modifier, hover, modified_key, press
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import capture, named_controls, resize
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import browser_states, click, close, history, launch, right_click, wait_for
from qualify_spectrum import click_control, print_window
from qualify_waveform import screen_point, wheel
from ui_automation import window_query


def heart_contrast(hwnd, bounds):
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise RuntimeError("Missing native frame bounds")
    x, y, width, height = bounds
    x, y = x + width // 2 - frame.left, y + height // 2 - frame.top
    patch = print_window(hwnd).convert("L").crop((x - 9, y - 9, x + 10, y + 10))
    low, high = patch.getextrema()
    return high - low


def selected_rows(hwnd):
    return window_query(hwnd, r"""
$rows = [Windows.Automation.PropertyCondition]::new(
    [Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::DataItem)
foreach ($row in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $rows)) {
    $p = $null
    if ($row.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p) -and $p.Current.IsSelected) {
        $row.Current.Name
    }
}
""")


def expect_selection(hwnd, *prefixes):
    def matches():
        rows = selected_rows(hwnd)
        return len(rows) == len(prefixes) and all(row.startswith(prefix) for row, prefix in zip(rows, prefixes))
    until(matches, message=f"selected rows {prefixes}")


def artwork_pixels(hwnd, bounds):
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise RuntimeError("Missing native frame bounds")
    x, y, w, h = bounds
    x, y = x - frame.left, y - frame.top
    # Exclude the keyboard focus border, include the former bottom-right badge.
    inset = round(5 * C.windll.user32.GetDpiForWindow(hwnd) / 96)
    return print_window(hwnd).convert("RGB").crop((x + inset, y + inset, x + w - inset, y + h - inset)).tobytes()


def check_full_width_row(hwnd):
    controls = named_controls(hwnd)
    grid = next(r for r in controls if r["kind"] == "DataGrid" and r["name"] == "Track list")
    row = next(r for r in controls if r["kind"] == "DataItem" and r["name"].startswith("1, Mirror Hall"))
    assert abs(grid["x"] - row["x"]) <= 1 and abs(grid["width"] - row["width"]) <= 1, (grid, row)


def stacked_artist(app, hwnd, output):
    rows = named_controls(hwnd)
    grid = next(r for r in rows if r["kind"] == "DataGrid" and r["name"] == "Track list")
    row = next(r for r in rows if r["kind"] == "DataItem" and r["name"].startswith("1, Mirror Hall"))
    dpi = C.windll.user32.GetDpiForWindow(hwnd)
    grid_width_logical = grid["width"] * 96 / dpi
    assert grid_width_logical < 520, (
        "The stacked journey needs the allocated narrow table", grid, grid_width_logical, dpi
    )
    artist = next(r for r in rows if r["name"] == "Open artist Mona Vale"
                  and row["y"] <= r["y"] < row["y"] + row["height"])
    assert grid["x"] <= row["x"] and row["x"] + row["width"] <= grid["x"] + grid["width"], (grid, row)
    assert artist["x"] >= row["x"] and artist["x"] + artist["width"] <= row["x"] + row["width"], (artist, row)
    y = artist["y"] + artist["height"] // 2
    blank = W.POINT(row["x"] + row["width"] * 2 // 3, y)
    assert y > row["y"] + row["height"] // 2, (artist, row)
    assert artist["x"] + artist["width"] < blank.x, (artist, blank.x)
    (output / "stacked-artist-geometry.json").write_text(
        json.dumps(dict(dpi=dpi, grid_device=grid, grid_logical=grid_width_logical,
                        stacked_threshold=520, row_device=row, artist_device=artist,
                        blank=dict(x=blank.x, y=blank.y)), indent=2), encoding="utf-8")
    click_control(hwnd, blank)
    expect_selection(hwnd, "1, Mirror Hall")
    capture(hwnd, output / "stacked-artist.png")
    click_control(hwnd, W.POINT(artist["x"] + artist["width"] // 2, y))
    wait_for(app, "Locations for Mona Vale")
    history(hwnd, blank)
    wait_for(app, "Artwork of Live Set")


def set_center_split(workspace, sizes):
    state = json.loads(workspace.read_text(encoding="utf-8"))
    state["layout"]["center"]["info"]["stack"]["sizes"] = sizes
    workspace.write_text(json.dumps(state), encoding="utf-8")


def review_navigation(app, hwnd, art, output):
    mirror, carrier, glow = "1, Mirror Hall", "2, Carrier Wave", "3, Afterglow"

    def select(prefix, additive=False):
        row = next(r for r in named_controls(hwnd) if r["kind"] == "DataItem" and r["name"].startswith(prefix))
        # Select through the title, clear of the separate artist and Favorite actions.
        point = W.POINT(row["x"] + row["width"] // 4, row["y"] + row["height"] // 2)
        if additive:
            with held_modifier(hwnd, 0x11):
                click_control(hwnd, point)
        else:
            click_control(hwnd, point)

    select(mirror)
    expect_selection(hwnd, mirror)
    modified_key(hwnd, 0x10, 0x28)
    expect_selection(hwnd, mirror, carrier)
    press(hwnd, 0x28)
    expect_selection(hwnd, glow)
    select(mirror, additive=True)
    expect_selection(hwnd, mirror, glow)
    capture(hwnd, output / "additive.png")
    press(hwnd, 0x28)
    expect_selection(hwnd, carrier)
    modified_key(hwnd, 0x10, 0x26)
    expect_selection(hwnd, mirror, carrier)
    press(hwnd, 0x1B)
    expect_selection(hwnd)
    press(hwnd, 0x28)
    expect_selection(hwnd, "Disc 1")
    press(hwnd, 0x23)
    expect_selection(hwnd, "7, Opening Signal")
    press(hwnd, 0x24)
    expect_selection(hwnd, "Disc 1")
    press(hwnd, 0x22)
    first_page = until(lambda: (r := selected_rows(hwnd)) and not r[0].startswith("Disc 1") and r,
                       message="Page Down moved the cursor")
    press(hwnd, 0x21)
    until(lambda: (r := selected_rows(hwnd)) and r != first_page, message="Page Up moved back")
    press(hwnd, 0x23)
    expect_selection(hwnd, "7, Opening Signal")
    # Cross the boundary in both directions. Shift selection skips the disc divider.
    select("1, Second Wind")
    press(hwnd, 0x26)
    expect_selection(hwnd, "Pre-track audio")
    press(hwnd, 0x26)
    expect_selection(hwnd, "Disc 2")
    press(hwnd, 0x26)
    expect_selection(hwnd, "12, Static Bloom")
    modified_key(hwnd, 0x10, 0x28)
    expect_selection(hwnd, "12, Static Bloom", "Pre-track audio")
    press(hwnd, 0x28)
    expect_selection(hwnd, "1, Second Wind")
    press(hwnd, 0x0D)
    wait_for(app, "Pause")
    # Return to the cover with playback well below the visible range.
    wheel(hwnd, .66, .64, 2400)
    wait_for(app, "Artwork of Live Set")
    assert control_rects(hwnd, ["Artwork of Live Set"])[0] == art


def disc_navigator(app, hwnd, output):
    """Open Disc 2 and return to the release through the navigator beside the tracks.

    The disc keeps the release's place: the identity stays where it was, the
    disc's own rows replace the release's, and Back or All Discs return to the
    release with Disc 2 selected. The scrolled viewport is restored by Back.

    In a short window the navigator lies below the identity column's visible
    end, so the column scrolls, without moving the tracks, until Disc 2 is
    fully above the player bar."""
    def choices():
        found = [c for c in named_controls(hwnd)
                 if c["kind"] == "Button" and c["name"] in ("All 2 discs", "Disc 1", "Disc 2")]
        assert [c["name"] for c in found] == ["All 2 discs", "Disc 1", "Disc 2"], found
        return found

    scrolled = next(c["name"] for c in named_controls(hwnd) if c["kind"] == "DataItem" and c["name"])
    player_bar, = control_rects(hwnd, ["Player bar"])
    art = control_rects(hwnd, ["Artwork of Live Set"])[0]
    client = W.RECT()
    assert C.windll.user32.GetClientRect(hwnd, C.byref(client))
    origin = W.POINT(0, 0)
    assert C.windll.user32.ClientToScreen(hwnd, C.byref(origin))
    column = ((art[0] + art[2] / 2 - origin.x) / client.right, (art[1] + art[3] / 2 - origin.y) / client.bottom)
    column_scrolls = 0
    trail = [art]
    while (cd2 := choices()[2])["y"] + cd2["height"] > player_bar[1]:
        assert column_scrolls < 12, ("Disc 2 stays below the player bar", cd2, player_bar)
        wheel(hwnd, *column, -120)
        column_scrolls += 1
        until(lambda: control_rects(hwnd, ["Artwork of Live Set"])[0] != art, message="the identity column scrolls")
        art = control_rects(hwnd, ["Artwork of Live Set"])[0]
        trail.append(art)
    assert next(c["name"] for c in named_controls(hwnd)
                if c["kind"] == "DataItem" and c["name"]) == scrolled, "the tracks kept their place"
    names = [c["name"] for c in choices()]
    point = W.POINT(cd2["x"] + cd2["width"] // 2, cd2["y"] + cd2["height"] // 2)
    click_control(hwnd, point)
    try:
        wait_for(app, "Play Disc")
    except RuntimeError:
        controls = named_controls(hwnd)
        (output / "disc-click-controls.json").write_text(json.dumps(controls, indent=2), encoding="utf-8")
        capture(hwnd, output / "disc-click.png")
        raise
    until(lambda: not any(c["name"].startswith("Disc 1") for c in named_controls(hwnd) if c["kind"] == "DataItem"),
          message="Disc 2 lists only its own rows")
    moved = control_rects(hwnd, ["Artwork of Live Set"])[0]
    assert moved == art, ("the identity moved when Disc 2 opened", trail, moved)
    capture(hwnd, output / "navigator-cd2.png")
    history(hwnd, W.POINT(art[0] + art[2] // 2, art[1] + art[3] // 2))
    until(lambda: "Play Disc" not in {c["name"] for c in named_controls(hwnd)}, message="Back to the release")
    until(lambda: next(c["name"] for c in named_controls(hwnd)
                       if c["kind"] == "DataItem" and c["name"]) == scrolled,
          message="Back restored the scrolled release")
    history(hwnd, W.POINT(art[0] + art[2] // 2, art[1] + art[3] // 2), forward=True)
    wait_for(app, "Play Disc")
    playing = "Pause" in {c["name"] for c in named_controls(hwnd)}
    control_rects(hwnd, ["All 2 discs"], focus=True)
    press(hwnd, 0x20)
    until(lambda: "Play Disc" not in {c["name"] for c in named_controls(hwnd)}, message="Space chose All Discs")
    expect_selection(hwnd, "Disc 2")
    # Space chose the scope; it did not pause or resume playback.
    assert ("Pause" in {c["name"] for c in named_controls(hwnd)}) == playing, "Space toggled playback"
    return dict(choices=names, column_scrolls=column_scrolls)


def long_credits(exe, profile, root, albums, output):
    title = "Live Set from the Northern Sound Archive"
    credit = "Meridian Collective with the Northern Radio Orchestra"
    subtitle = "Evening broadcast from the waterfront concert hall"
    album = albums["Live Set (CD1)"]
    # Author the long identity in the disposable CUE sheets so a rescan
    # rebuilds the same disc membership from the real source.
    for number in (1, 2):
        folder = profile / "Presentation Library" / "Live Set" / f"CD {number}"
        sheet, = folder.glob("*.cue")
        old_title = f"Live Set (CD{number})"
        disc_title = f"{title} (CD{number})" + (f" - {subtitle}" if number == 1 else "")
        cue = sheet.read_text().replace(f'TITLE "{old_title}"', f'TITLE "{disc_title}"', 1)
        sheet.write_text(cue.replace('PERFORMER "Various Artists"', f'PERFORMER "{credit}"', 1))
    current = dict(location=dict(Disc=dict(root=root, id=album, title=title)))
    cfg = settings(current, {})
    cfg["layout"]["center"]["info"]["stack"]["sizes"] = [680, 294]
    app = launch(exe, profile, cfg)
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 970, 820)
        wait_for(app, "Play Disc")
        wait_for(app, "Artwork of " + title)
        grid, = control_rects(hwnd, ["Track list"])
        heading, play, add = control_rects(hwnd, [title, "Play Disc", "Add to Playlist"], min_y=grid[1])
        # The 294 px functional pane has 4 px table insets on each side.
        assert abs(grid[2] * 96 / dpi - 286) <= 1, grid
        rows = [r for r in named_controls(hwnd) if r["kind"] == "DataItem"]
        assert rows and heading[1] >= grid[1] and heading[1] + heading[3] <= play[1], (heading, play)
        assert play[1] == add[1] and play[1] + play[3] < rows[0]["y"], (play, rows[0])
        capture(hwnd, output / "minimum-disc.png")
        wheel(hwnd, .85, .55, -120)
        until(lambda: control_rects(hwnd, ["Play Disc"])[0][1] < play[1], message="scrolled within introduction")
    finally:
        close(app)
    workspace = profile / "workspace-v1.json"
    saved = browser_states(workspace)[1]["current"]["bookmark"]["viewport"]
    assert saved["anchor"] is None and saved["scroll"] > 0, saved
    app = launch(exe, profile)
    try:
        hwnd = wait_for(app)
        resize(hwnd, 970, 820)
        wait_for(app, "Play Disc")
        until(lambda: abs(control_rects(hwnd, ["Play Disc"])[0][1] - (play[1] - saved["scroll"] * dpi / 96)) <= 2,
              message="restored offset inside the measured introduction")
    finally:
        close(app)
    return dict(width=grid[2] * 96 / dpi, heading=heading, actions=play, first_row=rows[0]["y"],
                introduction_scroll=saved["scroll"])



def restored_empty_release(exe, profile, current):
    # Keep the release empty after the asynchronous listing settles. This
    # exercises the virtual list's empty row even on a very fast catalog.
    workspace = settings(dict(current, query="absent-release-recording-xyz"), {})
    app = launch(exe, profile, workspace)
    try:
        hwnd, _ = wait_for(app, "No matching tracks")
        wait_for(app, "Track list")
        click(app, "Clear and close filter")
        until(lambda: any(r["kind"] == "DataItem" and r["name"].startswith("1, Mirror Hall")
                          for r in named_controls(hwnd)), message="clearing the filter restores the CUE tracks")
    finally:
        close(app)


def journey(exe, test_exe, output, empty_only=False):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    current, prefs, _ = scenarios(root, albums, profile / "Presentation Library")["release-cue"]
    restored_empty_release(exe, profile, current)
    if empty_only:
        return
    workspace = profile / "workspace-v1.json"
    workspace_settings = settings(current, dict(prefs, release_layout="automatic"))
    # Keep a wide, current workspace split for the adaptive release tests.
    workspace_settings["layout"]["center"]["info"]["stack"]["sizes"] = [430, 1190]
    app = launch(exe, profile, workspace_settings)
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1240, 670)
        wait_for(app, "Remove from Favorites")
        def layout_menu(expected):
            click(app, "Panel menu", role="Button")
            wait_for(app, "Single column")
            item = accessibility(hwnd, ["Single column"])["Single column"]
            assert item["toggle"] == expected, item
            names = {c["name"] for c in named_controls(hwnd)}
            assert not {"Automatic", "Two columns"} & names, names

        def beside():
            art = control_rects(hwnd, ["Artwork of Live Set"])[0]
            rows = [r for r in named_controls(hwnd) if r["kind"] == "DataItem" and r["name"]]
            return bool(rows and rows[0]["x"] >= art[0] + art[2])

        named = named_controls(hwnd)
        controls = {c["name"] for c in named}
        assert {"Library", "Files", "Add Music Folder…", "New Playlist"} <= controls
        assert "View: Release layout" not in controls, sorted(controls)
        # Only the multi-tab Library group reserves an Add Panel slot. The
        # single-panel browser header uses its space for its own controls.
        art = control_rects(hwnd, ["Artwork of Live Set"])[0]
        assert all(c["x"] < art[0] for c in named if c["name"] == "Add Panel"), named
        until(beside, message="migrated two-column preference uses automatic layout")
        check_full_width_row(hwnd)
        layout_menu("Off")
        click(app, "Single column")
        until(lambda: not beside(), message="stacked release preference")
        capture(hwnd, output / "single-column.png")
        close(app)
        assert browser_states(workspace)[1]["prefs"]["release_layout"] == "single"
        app = launch(exe, profile)
        hwnd, _ = wait_for(app, "Remove from Favorites")
        resize(hwnd, 1240, 670)
        assert not beside()
        layout_menu("On")
        capture(hwnd, output / "release-panel-menu.png")
        click(app, "Single column")
        until(beside, message="unchecking Single column restores the adaptive release")
        resize(hwnd, 720, 840)
        until(lambda: not beside(), message="columns yield to the neighboring pane")
        check_full_width_row(hwnd)
        resize(hwnd, 1240, 670)
        until(beside, message="adaptive columns return after growing")
        close(app)
        # At the minimum window the Library folds and the Browser keeps more
        # than the compilation threshold. A saved split that gives the Library
        # most of the width allocates the Browser less.
        set_center_split(workspace, [900, 400])
        app = launch(exe, profile)
        hwnd, _ = wait_for(app, "Remove from Favorites")
        resize(hwnd, 1240, 670)
        stacked_artist(app, hwnd, output)
        close(app)
        set_center_split(workspace, [430, 1190])
        app = launch(exe, profile)
        hwnd, _ = wait_for(app, "Remove from Favorites")
        resize(hwnd, 1240, 670)
        until(beside, message="the wide split restores adaptive columns")
        artist = next(r for r in named_controls(hwnd) if r["kind"] == "Hyperlink" and r["name"].startswith("Open artist "))
        control_rects(hwnd, [artist["name"]], focus=True)
        press(hwnd, 0x0D)
        wait_for(app, "Locations for " + artist["name"].removeprefix("Open artist "))
        history(hwnd, screen_point(hwnd, .66, .64))
        wait_for(app, "Artwork of Live Set")
        toolbar, art, add, heart = control_rects(
            hwnd, ["Location", "Artwork of Live Set", "Add to Playlist", "Remove from Favorites"])
        play = control_rects(hwnd, ["Play"], min_y=add[1])[0]
        assert play[1] == add[1] and play[3] == add[3] and add[2] == add[3], (play, add)
        hover(hwnd, toolbar[0] + 8, toolbar[1] + 8)
        until(lambda: heart_contrast(hwnd, heart) == 0, message="hidden saved Favorite")
        y = heart[1] + heart[3] // 2
        # A non-input desktop can deliver a leave between synthetic moves.
        # Exercise movement within the row and sample the resulting native frame.
        row = next(r for r in named_controls(hwnd) if r["kind"] == "DataItem" and r["y"] <= y < r["y"] + r["height"]
                   and r["x"] <= heart[0] < r["x"] + r["width"])
        stop = threading.Event()
        def move_within_row():
            for offset in cycle(range(3)):
                hover(hwnd, row["x"] + row["width"] // 3 + offset, y)
                if stop.wait(.003):
                    return
        motion = threading.Thread(target=move_within_row, daemon=True)
        motion.start()
        try:
            until(lambda: heart_contrast(hwnd, heart) > 30, message="row-wide Favorite disclosure")
            assert control_rects(hwnd, ["Remove from Favorites"])[0] == heart
            capture(hwnd, output / "favorite-hover.png")
        finally:
            stop.set()
            motion.join()
        hover(hwnd, toolbar[0] + 8, toolbar[1] + 8)
        control_rects(hwnd, ["Remove from Favorites"], focus=True)
        press(hwnd, 0x0D)
        def same_slot(label):
            return any((r["x"], r["y"], r["width"], r["height"]) == heart
                       for r in named_controls(hwnd) if r["name"] == label)
        until(lambda: same_slot("Add to Favorites"), message="Enter cleared only the focused Favorite")
        until(lambda: heart_contrast(hwnd, heart) > 30, message="visible focused outline heart")
        press(hwnd, 0x20)
        until(lambda: same_slot("Remove from Favorites"), message="Space restored the focused Favorite")
        capture(hwnd, output / "favorite-focus.png")
        # Extend across two musical rows, then open the context menu on the selection.
        title_x = art[0] + art[2] + 30
        click_control(hwnd, W.POINT(title_x, y))
        modified_key(hwnd, 0x10, 0x28)
        right_click(hwnd, W.POINT(title_x, y))
        wait_for(app, "Add 2 Tracks to Queue")
        press(hwnd, 0x1B)
        until(lambda: "Add 2 Tracks to Queue" not in {c["name"] for c in named_controls(hwnd)},
              message="selection menu dismissed")
        baseline = artwork_pixels(hwnd, art)
        review_navigation(app, hwnd, art, output)
        assert artwork_pixels(hwnd, art) == baseline, "cover changed with offscreen playing track"
        click(app, "Pause")
        wait_for(app, "Live Set · Paused")
        assert artwork_pixels(hwnd, art) == baseline, "cover changed on pause"
        capture(hwnd, output / "paused-artwork.png")
        for key in (0x0D, 0x20):
            control_rects(hwnd, ["Artwork of Live Set"], focus=True)
            press(hwnd, key)
            wait_for(app, "Close Artwork")
            click(app, "Close Artwork")
            wait_for(app, "Live Set · Paused")
        click(app, "Artwork of Live Set")
        wait_for(app, "Close Artwork")
        capture(hwnd, output / "artwork-reader.png")
        press(hwnd, 0x1B)
        wait_for(app, "Live Set · Paused")
        assert control_rects(hwnd, ["Artwork of Live Set"])[0] == art
        assert artwork_pixels(hwnd, art) == baseline, "cover changed after reading"
        click(app, "Play", min_y=add[1])
        wait_for(app, "Live Set · Now playing")
        target = screen_point(hwnd, .66, .64)
        hover(hwnd, target.x, target.y)
        first_row = next(c["name"] for c in named_controls(hwnd) if c["kind"] == "DataItem" and c["name"])
        wheel(hwnd, .66, .64, -1200)
        # A wide page keeps its identity beside the tracks while they scroll.
        until(lambda: next(c["name"] for c in named_controls(hwnd)
                           if c["kind"] == "DataItem" and c["name"]) != first_row,
              message="tracks scrolled beside the identity")
        assert control_rects(hwnd, ["Artwork of Live Set"])[0] == art
        assert control_rects(hwnd, ["Location"])[0] == toolbar
        capture(hwnd, output / "scrolled.png")
        cds = disc_navigator(app, hwnd, output)
        visible_row = next(c["name"] for c in named_controls(hwnd)
                           if c["kind"] == "DataItem" and c["name"])
    except Exception:
        if app.poll() is None:
            print_window(hwnd).save(output / "release-failure.png")
            (output / "release-controls.json").write_text(json.dumps(named_controls(hwnd)), encoding="utf-8")
        raise
    finally:
        close(app)
    saved = browser_states(workspace)[1]["current"]["bookmark"]["viewport"]
    assert saved["anchor"] and saved["scroll"] > 0, saved
    queue = json.loads(workspace.read_text(encoding="utf-8"))["queue"]["queue"]["entries"]
    assert len(queue) == 21 and queue[0]["track"]["title"] == "Pre-track audio", queue
    app = launch(exe, profile)
    try:
        # Playback status in a CD divider can change across a restart.
        hwnd, _ = wait_for(app, "Artwork of Live Set")
        identity = visible_row.split(" · Now playing")[0].split(" · Paused")[0]
        until(lambda: any(c["kind"] == "DataItem" and c["name"].startswith(identity)
                          for c in named_controls(hwnd)), message="restored release row")
        assert "Artwork of Live Set" in {c["name"] for c in named_controls(hwnd)}
    finally:
        close(app)
    assert browser_states(workspace)[1]["prefs"]["release_layout"] == "automatic"
    restored = browser_states(workspace)[1]["current"]["bookmark"]["viewport"]
    assert restored["anchor"] == saved["anchor"], (restored, saved)
    assert abs(restored["within_row"] - saved["within_row"]) < 1, (restored, saved)
    # Close a real window while its catalog is still inaccessible. A provisional
    # empty list must preserve the saved identity, selection and scroll offset.
    before_open = browser_states(workspace)[1]["current"]["bookmark"]
    with closing(sqlite3.connect(profile / "dekzer-library.sqlite3")) as locked:
        locked.execute("PRAGMA locking_mode=EXCLUSIVE")
        locked.execute("BEGIN EXCLUSIVE")
        app = launch(exe, profile)
        try:
            hwnd = wait_for(app)
            C.windll.user32.SendMessageW(hwnd, 0x0010, 0, 0)
        finally:
            locked.rollback()
    assert app.wait(15) == 0
    early_exit = browser_states(workspace)[1]["current"]["bookmark"]
    assert early_exit == before_open, (early_exit, before_open)
    geometry = long_credits(exe, profile, root, albums, output)
    (output / "result.json").write_text(json.dumps(dict(dpi=dpi, minimum_disc=geometry, action_height_px=play[3],
        authored_queue=len(queue), favorite_geometry=heart, viewport=restored, disc_navigator=cds), indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--empty-release-only", action="store_true",
                        help="Exercise the restored empty CUE release and clear its filter")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output, args.empty_release_only)
        except BaseException:
            (args.output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker", *(["--empty-release-only"] if args.empty_release_only else [])], 180)
