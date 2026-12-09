"""Capture the Music Browser's presentations of a seeded fixture library.

Seeds a fresh library of tagged albums, a compilation, an album without
artwork, a release of two disc folders, a two-CD CUE release and loose
unnumbered recordings, all with generated artwork and silent audio. Then
opens one browser beside the Library sidebar in each presentation and saves
a capture of it on a private desktop: Tracks, grouped Tracks, Releases,
release and album pages, the Library tree and the Files tree.

    python tools/capture_music_presentation.py <dekzer.exe> <test.exe> <output>
"""
import argparse
import json
import os
import shutil
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from private_desktop import run
from qualify_music_browser import close, panel, tabs, wait_for
from capture_reference_workspaces import capture, resize
from workspace_layout import LAYOUT_VERSION

WIDTH, HEIGHT = 1440, 900


def seed(test_exe, profile, opening_recording=None, *, prepare_library=None):
    profile.mkdir(parents=True, exist_ok=False)
    if opening_recording is not None:
        library = profile / "Presentation Library"
        library.mkdir()
        shutil.copyfile(opening_recording, library / "Opening Notes.wav")
    if prepare_library is not None:
        prepare_library(profile / "Presentation Library")
    subprocess.run([test_exe, "--ignored", "--exact", "browse::browser::tree::tests::seed_music_presentation"],
                   env=dict(os.environ, DEKZER_BROWSER_FIXTURE=str(profile)), check=True,
                   stdout=subprocess.DEVNULL)
    root = int((profile / "presentation-root.txt").read_text(encoding="ascii"))
    with sqlite3.connect(profile / "dekzer-library.sqlite3") as db:
        albums = {title: id for id, title in db.execute("SELECT id, title FROM discs")}
    return root, albums


def key(path):
    return str(path).lower()


def scenarios(root, albums, library):
    long_form, live_set = albums["Long Form (CD1)"], albums["Live Set (CD1)"]
    release = lambda id, title: dict(Release=dict(root=root, id=id, title=title))
    album = lambda title: dict(Album=dict(root=root, id=albums[title], title=title))
    tree = [dict(Collection=root), dict(Release=dict(Library=long_form)),
            dict(Disc=dict(Library=albums["Northern Lines"])),
            dict(Folder=[root, key(library / "Sketches")])]
    places = [dict(Folder=[None, key(library)]), dict(Folder=[None, key(library / "Live Set")])]
    return {
        "tracks": (dict(location=dict(Library=root), mode="tracks"), {}, "Presentation Library"),
        "tracks-grouped": (dict(location=dict(Library=root), mode="tracks"), dict(grouped=True), "Presentation Library"),
        "releases": (dict(location=dict(Library=root), mode="releases"), {}, "Presentation Library"),
        "release-cue": (dict(location=release(live_set, "Live Set")), {}, "Live Set"),
        "release-folders": (dict(location=release(long_form, "Long Form")), {}, "Long Form"),
        "album": (dict(location=album("Northern Lines")), {}, "Northern Lines"),
        "album-compilation": (dict(location=album("Night Transmissions")), {}, "Night Transmissions"),
        "album-no-artwork": (dict(location=album("Tidal")), {}, "Tidal"),
        "tree-library": (dict(location=dict(Library=root), mode="tree", tree_expanded=tree), {}, "Presentation Library"),
        "tree-files": (dict(location=dict(Folder=str(library)), mode="tree", root=str(library.parent),
                                tree_expanded=places), {}, "Presentation Library"),
    }


def settings(current, prefs):
    browser = panel("browser", 1, current=current, prefs=dict(mode=current.get("mode", "tracks"), **prefs))
    center = dict(panel_name="StackPanel", children=[tabs(panel("library", 2), panel("files", 3)), tabs(browser)],
                  info=dict(stack=dict(axis=0, sizes=[250, 1190])))
    return dict(volume=0.0, layout=dict(version=LAYOUT_VERSION, center=center), workspace=dict(active=1),
                window=dict(close_to_tray=False))


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    library = profile / "Presentation Library"
    results = {}
    for name, (current, prefs, label) in scenarios(root, albums, library).items():
        (profile / "workspace-v1.json").write_text(json.dumps(settings(current, prefs)), encoding="utf-8")
        with (profile / "native.log").open("ab") as log:
            process = subprocess.Popen([exe, "--qualify-silent"], env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile)),
                                       stdout=log, stderr=log)
        try:
            hwnd = wait_for(process, timeout=20)
            results.setdefault("dpi", resize(hwnd, WIDTH, HEIGHT))
            # Only the fixture may appear: a destination that failed to load
            # falls back to a real folder, which is never captured.
            try:
                wait_for(process, label, timeout=20)
            except RuntimeError:
                results[name] = f"skipped: {label!r} not shown"
                continue
            time.sleep(2.0)
            capture(hwnd, output / f"{name}.png")
            results[name] = "captured"
        finally:
            close(process)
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
            (args.output / "capture-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 900)
