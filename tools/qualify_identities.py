"""Qualify playlist identities and the native image picker in a silent, private desktop.

Builds its own library beside the output: the Music Browser fixture, with its
loose recording lengthened to 400 s so playback outlasts the journey, indexed
by the qualification player, and a "Long Session" playlist of that recording
and Chapter 01. The journey copies that library into a fresh profile, opens
the Playlists list beside the playlist page, and drives the cover editor with
the real Windows file dialog: cancellation, an unreadable file, replacement,
a superseded import, a reset during an import, keyboard choices while music
plays, duplication, deletion and a restart. Every input goes only to the
windows this run creates, and original images are only read. result.json
records the seeding time, each phase's seconds and launches, and
`complete: true` only after every phase passed.

    python tools/qualify_identities.py <dekzer-qualification.exe> <fixture test.exe> <output>
"""
import argparse
import ctypes as C
import json
import math
import os
from pathlib import Path
import sqlite3
import struct
import sys
import time
import traceback
import wave
from ctypes import wintypes as W

from PIL import Image
from contextlib import closing

from capture_interface import control_rects, press
from journey_phases import Phases
from libtest import run_one
from private_desktop import run
from qualify_music_browser import close, launch, panel, register_fixture, right_click, tabs, wait_for
from qualify_spectrum import click_control, control_centers, find_window, screenshot
from ui_automation import MissingControl, window_query
from workspace_layout import LAYOUT_VERSION


def layout(playlist):
    overview = tabs(panel("browser", 1, current=dict(location="Playlists", mode="tracks", query="")))
    page = tabs(panel("browser", 4, current=dict(location=dict(Playlist=playlist), mode="tracks", query="")))
    center = dict(panel_name="StackPanel",
                  children=[tabs(panel("library", 2), panel("files", 3)), overview, page],
                  info=dict(stack=dict(axis=0, sizes=[260, 520, 700])))
    return dict(volume=0.0, layout=dict(version=LAYOUT_VERSION, center=center), workspace=dict(active=4),
                window=dict(close_to_tray=False))


def rows(output, playlist):
    db = sqlite3.connect(f"file:{output / 'dekzer-library.sqlite3'}?mode=ro", uri=True)
    try:
        return dict(db.execute("SELECT kind || ':' || subject, identity FROM identities").fetchall()), \
            [r[0] for r in db.execute("SELECT file FROM images ORDER BY file")]
    finally:
        db.close()


def sidebar_row(hwnd, label):
    """The leftmost control named `label` below the tabs: its Library row."""
    script = r"""
$match = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $env:DEKZER_LABEL)
$all = $root.FindAll([Windows.Automation.TreeScope]::Descendants, $match)
for ($i=0; $i -lt $all.Count; $i++) { $r = $all.Item($i).Current.BoundingRectangle; Write-Output ("{0} {1} {2} {3}" -f [int]$r.X,[int]$r.Y,[int]$r.Width,[int]$r.Height) }
"""
    found = window_query(hwnd, script, timeout=20, DEKZER_LABEL=label)
    rects = [tuple(map(int, line.split())) for line in found if line.strip()]
    top = min(r[1] for r in rects) + 1
    x, y, w, h = min((r for r in rects if r[1] > top and r[2] > 0), key=lambda r: r[0])
    return W.POINT(x + w // 2, y + h // 2)


def stored(output):
    """The content digests of the images in Library/Artwork. Each stored
    image has a file of its own, named by its digest and its row."""
    folder = output / "Library" / "Artwork"
    return sorted(p.stem.split("-")[0] for p in folder.glob("*.png")) if folder.is_dir() else []


def published(output, playlist):
    """The committed choice and its published bytes, including during history retention."""
    choices, registered = rows(output, playlist)
    name = json.loads(choices.get(f"0:{playlist}", "{}")).get("file")
    if name and name in registered and (output / "Library" / "Artwork" / name).is_file():
        return name.split("-")[0]


def playlist_state(output, playlist):
    with sqlite3.connect((output / "dekzer-library.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
        return (db.execute("SELECT id,name FROM playlists WHERE id=?", (playlist,)).fetchone(),
                db.execute("SELECT id,track_id,position,added_at FROM playlist_entries "
                           "WHERE playlist_id=? ORDER BY position,id", (playlist,)).fetchall())


def until(condition, timeout=15, message="condition"):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(0.2)
    raise RuntimeError(f"Timed out waiting for {message}")


def dialog(pid):
    """The process's open file dialog, found by its standard Open button."""
    found = []

    @C.WINFUNCTYPE(C.c_bool, C.c_void_p, C.c_void_p)
    def visit(hwnd, _):
        owner = C.c_ulong()
        C.windll.user32.GetWindowThreadProcessId(hwnd, C.byref(owner))
        name = C.create_unicode_buffer(64)
        C.windll.user32.GetClassNameW(hwnd, name, 64)
        if owner.value == pid and name.value == "#32770" and C.windll.user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True
    C.windll.user32.EnumWindows(visit, 0)
    return found[0] if found else None


def answer(process, path):
    """Enters `path` in the native dialog and opens it, or cancels with None."""
    hwnd = until(lambda: dialog(process.pid), message="the native file dialog")
    user32 = C.windll.user32
    user32.GetDlgItem.restype = C.c_void_p
    user32.SendMessageW.argtypes = [C.c_void_p, C.c_uint, C.c_size_t, C.c_void_p]
    if path is not None:
        # The file name box (control 1148) appears a moment after the window.
        name = until(lambda: user32.GetDlgItem(C.c_void_p(hwnd), 1148), message="the file name box")
        user32.SendMessageW(name, 0x000C, 0, C.cast(C.c_wchar_p(str(path)), C.c_void_p))  # WM_SETTEXT
    # WM_COMMAND with IDOK opens the named file; IDCANCEL closes the dialog.
    user32.PostMessageW(C.c_void_p(hwnd), 0x0111, 1 if path is not None else 2, 0)
    until(lambda: dialog(process.pid) is None, message="the file dialog to close")


def choose(process, path):
    hwnd = find_window(process.pid)
    label = "Choose Another Image…" if present(process, "Choose Another Image…") else "Choose Image…"
    click_control(hwnd, wait_for(process, label)[1])
    answer(process, path)


def present(process, label):
    try:
        control_centers(find_window(process.pid), [label])
        return True
    except MissingControl:
        return False


def images(output):
    pictures = output.parent / (output.name + "-pictures")
    pictures.mkdir(exist_ok=True)
    gradient = lambda w, h, a, b: Image.linear_gradient("L").resize((w, h)).convert("RGB").point(
        lambda v: v * a // 255 + b)
    gradient(600, 600, 180, 40).save(pictures / "red.png")
    gradient(1200, 800, 120, 100).rotate(90, expand=True).save(pictures / "blue.jpg", quality=90)
    # Large enough that preparing it takes a moment, so another choice can
    # overtake it, and within the decoder's limits.
    gradient(5000, 5000, 200, 30).save(pictures / "large.jpg", quality=85)
    (pictures / "broken.png").write_bytes(b"not an image")
    return {p.stem: p for p in pictures.iterdir()}


PLAYLIST = "Long Session"
SEED_TEST = "browse::browser::tree::tests::seed_music_browser_qualification"
LONG_SECONDS = 400


def write_long_recording(path):
    """A quiet 400 s, 8 kHz mono tone: playback outlasts the whole journey."""
    period = b"".join(struct.pack("<h", round(600 * math.sin(2 * math.pi * i / 40))) for i in range(40))
    with wave.open(str(path), "wb") as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(8000)
        audio.writeframes(period * (LONG_SECONDS * 8000 // 40))


def seed(exe, test_exe, folder):
    """Build the journey's library in `folder`: the Music Browser fixture with
    a long loose recording, indexed by the player, and the Long Session
    playlist. Returns the library database."""
    folder.mkdir(parents=True, exist_ok=False)
    run_one(test_exe, SEED_TEST, env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(folder)))
    collection = folder / "Reference Library"
    write_long_recording(collection / "Archive" / "Loose Recording.wav")
    register_fixture(exe, folder, collection)
    library = folder / "dekzer-library.sqlite3"
    with closing(sqlite3.connect(library)) as db, db:
        long, = db.execute("SELECT id FROM tracks WHERE title='Loose Recording' AND present=1 AND duration>=?",
                           (LONG_SECONDS - 1,)).fetchone()
        chapter, = db.execute("SELECT min(id) FROM tracks WHERE title='Chapter 01' AND present=1").fetchone()
        assert chapter is not None, "the fixture has no Chapter 01"
        now = int(time.time())
        playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES(?,?,?)",
                              (PLAYLIST, now, now)).lastrowid
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,?)",
                       [(playlist, track, position, now) for position, track in enumerate((long, chapter))])
    return library


def journey(exe, test_exe, output):
    """Seed beside `output`, then qualify; result.json records every phase."""
    output.mkdir(parents=True, exist_ok=False)
    result = {}
    phases = Phases(PHASES, PHASES, result, output / "result.json")
    library = phases.run("seed", seed, exe, test_exe, output.parent / (output.name + "-seed"))
    state = {}
    phases.run("picker", picker, exe, library, PLAYLIST, output, result, state)
    phases.run("restart", restart, exe, PLAYLIST, output, result, state)
    phases.run("reclamation", reclamation, exe, output, result, state)
    phases.finish()


PHASES = ("seed", "picker", "restart", "reclamation")


def picker(exe, library, name, output, results, state):
    source = sqlite3.connect(f"{library.as_uri()}?mode=ro", uri=True)
    db = sqlite3.connect(output / "dekzer-library.sqlite3")
    try:
        source.backup(db)
        playlist = db.execute("SELECT id FROM playlists WHERE name = ?", (name,)).fetchone()[0]
    finally:
        source.close()
        db.close()
    key = f"0:{playlist}"
    pictures = images(output)
    state.update(playlist=playlist, originals={p: p.read_bytes() for p in pictures.values()})
    process = launch(exe, output, layout(playlist))
    try:
        hwnd, _ = wait_for(process, "Play Playlist", timeout=20)
        time.sleep(1.5)
        screenshot(hwnd, output / "start.png")
        # Play Playlist plays the whole playlist from its first entry.
        click_control(hwnd, wait_for(process, "Play Playlist")[1])
        wait_for(process, "Pause")
        results["play_playlist"] = True

        click_control(hwnd, wait_for(process, "Appearance…")[1])
        wait_for(process, "Reset to Default")
        click_control(hwnd, wait_for(process, "Image")[1])
        # Cancel changes nothing.
        choose(process, None)
        assert key not in rows(output, playlist)[0]
        # An unreadable file is refused with a notice.
        choose(process, pictures["broken"])
        notice = "Cover choices could not be saved: That file could not be read as a PNG or JPEG image."
        wait_for(process, notice, timeout=5)
        screenshot(hwnd, output / "unreadable.png")
        results["unreadable_notice_exposed"] = True
        assert key not in rows(output, playlist)[0] and not stored(output)
        # Replace the visible image while the earlier choice remains recoverable.
        choose(process, pictures["red"])
        first = until(lambda: published(output, playlist), message="the first image")
        time.sleep(0.5)
        screenshot(hwnd, output / "editor-image.png")
        choose(process, pictures["blue"])
        until(lambda: (current := published(output, playlist)) and current != first, message="the replacement")
        # A slow import overtaken by a newer choice is discarded.
        choose(process, pictures["large"])
        choose(process, pictures["red"])
        until(lambda: published(output, playlist) == first, message="the newer choice")
        time.sleep(6)
        assert published(output, playlist) == first
        # Reset while an import is prepared: the reset stands.
        choose(process, pictures["large"])
        click_control(hwnd, wait_for(process, "Reset to Default")[1])
        time.sleep(6)
        choices, registered = rows(output, playlist)
        assert json.loads(choices[key]) == {"kind": "artwork"} and first in stored(output) and registered, (choices, registered)
        results["picker"] = dict(cancel=True, unreadable=True, replaced=True, superseded=True,
                                 reset_during_import=True)

        # Keyboard choices while music plays: Space and Enter choose, the
        # dialog stays open and playback continues.
        click_control(hwnd, wait_for(process, "Symbol")[1])
        control_rects(hwnd, ["Star"], focus=True)
        press(hwnd, 0x20)
        until(lambda: "star" in rows(output, playlist)[0].get(key, ""), message="Space to choose Star")
        press(hwnd, 0x09)
        press(hwnd, 0x0D)
        until(lambda: "star" not in rows(output, playlist)[0].get(key, "star"), message="Enter to choose")
        assert present(process, "Done") and present(process, "Pause")
        results["keyboard_during_playback"] = True
        click_control(hwnd, wait_for(process, "Image")[1])
        choose(process, pictures["red"])
        until(lambda: published(output, playlist) == first, message="the kept image")
        click_control(hwnd, wait_for(process, "Done")[1])
        time.sleep(1)
        screenshot(hwnd, output / "image-everywhere.png")

        # A duplicate shares the image; deleting it keeps the original's.
        right_click(hwnd, sidebar_row(hwnd, name))
        click_control(hwnd, wait_for(process, "Duplicate")[1])
        wait_for(process, "Playlist name")
        press(hwnd, 0x1B)
        copy = until(lambda: [k for k, v in rows(output, playlist)[0].items()
                              if k != key and k.startswith("0:") and "image" in v], message="the copy's identity")
        copy_id = int(copy[0].split(":")[1])
        assert published(output, copy_id) == first
        results["duplicate_shares_image"] = True
    finally:
        close(process)
    saved = json.loads((output / "workspace-v1.json").read_text(encoding="utf-8"))
    assert "identities" not in saved, "the workspace still records identities"
    state.update(first=first, copy=copy, copy_id=copy_id)


def restart(exe, name, output, results, state):
    """Deleting the copy after a restart, with undo and redo."""
    playlist, first, copy_id = state["playlist"], state["first"], state["copy_id"]
    process = launch(exe, output)
    try:
        hwnd, _ = wait_for(process, "Play Playlist", timeout=20)
        time.sleep(1.5)
        screenshot(hwnd, output / "restart.png")
        copy_name = f"{name} Copy"
        saved_copy = playlist_state(output, copy_id)
        assert saved_copy[0] and saved_copy[1]
        right_click(hwnd, sidebar_row(hwnd, copy_name))
        click_control(hwnd, wait_for(process, "Delete Playlist…")[1])
        click_control(hwnd, wait_for(process, "Delete Playlist")[1])
        until(lambda: playlist_state(output, copy_id) == (None, []), message="the copy to be deleted")
        click_control(hwnd, wait_for(process, "Dekzer menu")[1])
        click_control(hwnd, wait_for(process, "Undo Delete Playlist")[1])
        until(lambda: playlist_state(output, copy_id) == saved_copy, message="the complete copy to return")
        assert published(output, copy_id) == first
        click_control(hwnd, wait_for(process, "Dekzer menu")[1])
        click_control(hwnd, wait_for(process, "Redo Delete Playlist")[1])
        until(lambda: playlist_state(output, copy_id) == (None, []), message="deletion to be reapplied")
        assert published(output, playlist) == first
        results["restored_copy_identity_and_entries"] = True
    finally:
        close(process)


def reclamation(exe, output, results, state):
    """The next start reclaims the deleted copy's identity and keeps the image."""
    playlist, first, copy, originals = state["playlist"], state["first"], state["copy"], state["originals"]
    process = launch(exe, output)
    try:
        wait_for(process, "Play Playlist", timeout=20)
        until(lambda: copy[0] not in rows(output, playlist)[0], message="unlisted identity reclamation")
        assert stored(output) == [first]
        results["restart_and_delete"] = True
    finally:
        close(process)
    assert all(p.read_bytes() == data for p, data in originals.items()), "an original image changed"
    results["originals_unchanged"] = True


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
             str(args.output), "--worker"], 360)
