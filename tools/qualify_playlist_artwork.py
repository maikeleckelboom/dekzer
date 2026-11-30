"""Measure playlist scrolling and resizing during playback on a private desktop."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from PIL import Image
from capture_interface import resize
from private_desktop import run, verify_worker
from qualify_identities import layout
from qualify_music_browser import browser_states, click, close, launch, wait_for
from qualify_spectrum import Memory, screenshot


def fixture(test_exe, output):
    subprocess.run([test_exe, "--exact", "--ignored", "browser::tree::tests::seed_music_browser_qualification"],
                   env=dict(os.environ, DISQRO_BROWSER_FIXTURE=str(output)), check=True)
    with sqlite3.connect(output / "library.sqlite3") as db:
        tracks = [r[0] for r in db.execute("SELECT id FROM tracks ORDER BY id")]
        for album, folder in db.execute("SELECT id,folder FROM albums").fetchall():
            path = Path(folder).resolve() / "cover.png"
            assert output in path.parents
            Image.new("RGB", (192, 192), (album * 31 % 256, 60, album * 71 % 256)).save(path)
            db.execute("UPDATE albums SET cover=? WHERE id=?", (str(path), album))
        large = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES('Long Set',0,0)").lastrowid
        for index in range(128):
            playlist = db.execute("INSERT INTO playlists(name,created_at,modified_at) VALUES(?,0,0)",
                                  (f"Session {index:03}",)).lastrowid
            db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                           ((playlist, tracks[(index + n) % len(tracks)], n) for n in range(8)))
        db.executemany("INSERT INTO playlist_entries(playlist_id,track_id,position,added_at) VALUES(?,?,?,0)",
                       ((large, tracks[n % len(tracks)], n) for n in range(5000)))
    return large


def journey(exe, test_exe, output):
    desktop = verify_worker()
    output.mkdir(parents=True, exist_ok=False)
    playlist = fixture(test_exe, output)
    trace = output / "playback.csv"
    os.environ["DISQRO_PLAYBACK_TRACE"] = str(trace)
    process = launch(exe, output, layout(playlist))
    try:
        hwnd = click(process, "Play Playlist")
        wait_for(process, "Pause")
        dpi = resize(hwnd, 1480, 850)
        time.sleep(2)
        screenshot(hwnd, output / "start.png")
        for width in (1480, 1200, 980, 1360):
            resize(hwnd, width, 850)
            time.sleep(0.3)
            rect = W.RECT()
            assert C.windll.user32.GetClientRect(hwnd, C.byref(rect))
            for step in range(24):
                # The two independently docked tables share the row at this height.
                x = rect.right * (49 if step % 2 else 88) // 100
                p = W.POINT(x, rect.bottom * 55 // 100)
                C.windll.user32.ClientToScreen(hwnd, C.byref(p))
                C.windll.user32.SendMessageW(hwnd, 0x020A, (0xff88 << 16), (p.y << 16) | (p.x & 0xffff))
                time.sleep(0.035)
        wait_for(process, "Pause")
        screenshot(hwnd, output / "scrolled.png")
        # Track advances can legitimately repaint visible covers. Measure idle
        # only after the transport has actually paused and the view has settled.
        click(process, "Pause")
        wait_for(process, "Play")
        time.sleep(5)
        memory = Memory()
        memory.cb = C.sizeof(memory)
        if not C.windll.psapi.GetProcessMemoryInfo(W.HANDLE(int(process._handle)), C.byref(memory), memory.cb):
            raise C.WinError()
        with trace.open() as stream:
            samples = list(csv.DictReader(stream))
        result = dict(playlists=130, entries=5000, wheel_events=96, dpi=dpi, desktop=desktop,
                      private_mib=round(memory.private / 1048576, 1), peak_working_mib=round(memory.peak_working / 1048576, 1))
        for key in ("callbacks", "cover_requests", "cover_loads", "decode_errors", "device_errors", "browser_prepaints"):
            result[key] = sum(int(s[key]) for s in samples)
        result["settled_cover_loads"] = [int(s["cover_loads"]) for s in samples[-3:]]
        result["settled_cover_requests"] = [int(s["cover_requests"]) for s in samples[-3:]]
        result["browser_render_max_us"] = max(int(s["browser_render_max_us"]) for s in samples)
    finally:
        close(process)
    states = browser_states(output / "workspace-v1.json")
    result["viewports"] = {i: state["current"]["bookmark"]["viewport"] for i, state in states.items()}
    (output / "result.json").write_text(json.dumps(result, indent=2))
    assert all(v["scroll"] > 0 for v in result["viewports"].values()), result
    assert result["callbacks"] and not result["decode_errors"] and not result["device_errors"], result
    assert not any(result["settled_cover_loads"]) and not any(result["settled_cover_requests"]), result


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
            folder = args.output if args.output.is_dir() else args.output.parent
            (folder / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
             str(args.output), "--worker"], 150)
