"""Check musical navigation, click ownership and retention on a private desktop.

Supply a recording with a continuous metered grid near 74 seconds. FFmpeg
makes a short disposable CUE fixture. No source tags or audio are changed.
"""

import argparse
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from capture_interface import press
from qualify_settings import type_text
import qualify_musical_grid as grid


def prepare(exe, source, root, profile):
    folder = root / "media"
    folder.mkdir()
    profile.mkdir()
    cue = folder / "Split.cue"
    subprocess.run(["ffmpeg", "-loglevel", "error", "-i", source, "-t", "94",
                    "-map_metadata", "-1", "-ar", "44100", folder / "Split.wav"],
                   check=True, timeout=60)
    cue.write_text('PERFORMER "Ruler"\nTITLE "Crossing"\nFILE "Split.wav" WAVE\n' + "".join(
        f' TRACK 0{i} AUDIO\n  TITLE "Part {i}"\n  INDEX 01 {at}\n'
        for i, at in enumerate(["00:00:00", "01:14:15", "01:16:15"], 1)))
    os.environ["DEKZER_QUALIFY_FIXTURE_ROOT"] = str(folder)
    grid.prepare(exe, exe.with_name("dekzer-cli.exe"), profile, cue)
    ws = grid.workspace(cue)
    ws["show_full_program"] = True
    app = grid.launch(exe, profile, ws, source=cue)
    try:
        grid.wait_for(app, "Pause", role="Button", timeout=40)
        grid.click(app, "Pause", role="Button")
        grid.wait_for(app, "Play", role="Button")
    finally:
        grid.close(app)
    ws["queue"] = json.loads((profile / "workspace-v1.json").read_text())["queue"]
    return ws


def boundary(profile, forward, bars):
    path = profile / "dekzer-analysis.sqlite3"
    with sqlite3.connect(f"{path.as_uri()}?mode=ro", uri=True) as db:
        products = [json.loads(data) for data, in db.execute("SELECT data FROM artifacts WHERE product=5")]
    assert len(products) == 3
    data = sorted(products, key=lambda a: a["range"]["start"])[int(forward)]
    first, end = data["range"]["start"], data["range"]["end"]
    frames = []
    for section in data["timeline"]["sections"]:
        meter = section.get("meter")
        for i, frame in enumerate(section["frames"]):
            if first <= frame < end and (not bars or meter and (i - meter["phase"]) % meter["pulses"] == 0):
                frames.append(frame)
    return (frames[0 if forward else -1] - first) / data["timeline"]["rate"]


def inspect(exe, source, root):
    grid.verify_worker()
    profile = root / "profile"
    ws = prepare(exe, source, root, profile)

    def session(name, action, current=0, position=74.14, full=True):
        ws["show_full_program"] = full
        ws["queue"]["queue"]["current"] = current
        ws["queue"]["position"] = position
        app = grid.launch(exe, profile, ws)
        try:
            hwnd, _ = grid.wait_for(app, "Beatgrid tempo", timeout=30)
            grid.wait_for(app, "Play", role="Button")
            time.sleep(1)

            def capture(label):
                grid.screenshot(hwnd, root / f"{label}.png", attempts=4)
                (root / f"{label}.json").write_text(json.dumps(grid.named_controls(hwnd)))

            def menu(x):
                grid.right_click(hwnd, grid.screen_point(hwnd, x, .32))
                grid.wait_for(app, "Next Beat", role="MenuItem")

            action(app, hwnd, menu, capture)
        finally:
            grid.close(app)
        assert app.returncode == 0
        result = json.loads((profile / "workspace-v1.json").read_text())["queue"]
        (root / f"{name}-result.json").write_text(json.dumps(result))
        return result["queue"]["current"], result["position"]

    def track(app, hwnd, menu, capture):
        menu(.80)
        capture("track-menu")
        assert "Correct Beatgrid" not in {a["name"] for a in grid.named_controls(hwnd)}
        grid.click(app, "Next Bar", role="MenuItem")
        time.sleep(.4)
        press(hwnd, 0x1B)

    assert session("track", track, full=False) == (0, 74.14)
    for forward in (True, False):
        for bars in (False, True):
            name = ("Next" if forward else "Previous") + (" Bar" if bars else " Beat")

            def jump(app, hwnd, menu, capture, label=name):
                if label == "Next Beat":
                    capture("whole")
                menu(.68)
                grid.click(app, label, role="MenuItem")
                time.sleep(.8)
                capture(label.replace(" ", "-"))

            expected = boundary(profile, forward, bars)
            index, pos = session(name, jump, int(not forward), 74.14 if forward else .005)
            assert index == int(forward) and abs(pos - expected) <= 1 / 44100, (name, index, pos, expected)

    def relative(app, hwnd, menu, capture):
        menu(.80)
        grid.click(app, "Count This Bar as 1", role="MenuItem")
        time.sleep(.5)
        capture("relative")
        for _ in range(3):
            grid.wheel(hwnd, .7, .4, 120)
        time.sleep(.5)
        capture("magnified")
        menu(.70)
        grid.click(app, "Use Absolute Bar Numbers", role="MenuItem")
        time.sleep(.5)
        capture("absolute")

    def edit(app, hwnd, menu, capture):
        menu(.80)
        _, point = grid.wait_for(app, "Correct Beatgrid", role="MenuItem")
        grid.hover(hwnd, point.x, point.y)
        grid.click(app, "Set Beat Here", role="MenuItem")
        rows = grid.until(lambda: grid.saved(profile))
        assert len(rows) == 1
        path = profile / "dekzer-library.sqlite3"
        with sqlite3.connect(f"{path.as_uri()}?mode=ro", uri=True) as db:
            title, = db.execute("SELECT title FROM tracks WHERE id=?", (rows[0][0],)).fetchone()
        assert title == "Part 2"
        timing = json.loads(rows[0][2])["grid"]
        frames = [f for s in timing["sections"] for f in s["frames"]]
        assert frames and all(74.2 <= f / 44100 < 76.2 for f in frames)
        time.sleep(.8)
        capture("clicked")

    def key(app, hwnd, menu, capture):
        menu(.80)
        for label in ("Correct Key", "Major"):
            _, point = grid.wait_for(app, label, role="MenuItem")
            grid.hover(hwnd, point.x, point.y)
            time.sleep(.45)
        grid.click(app, "C major · 8B", role="MenuItem")
        grid.until(lambda: json.loads(grid.saved(profile)[0][2])["key"] is not None)
        time.sleep(.8)
        capture("with-key")

    for action in (relative, edit, key):
        assert session(action.__name__, action) == (0, 74.14)

    # Reopen a copy with only personal data. No product or job can supply the binding.
    original = profile / "dekzer-library.sqlite3"
    profile = root / "no-products"
    profile.mkdir()
    with (sqlite3.connect(f"{original.as_uri()}?mode=ro", uri=True) as db,
          sqlite3.connect(profile / original.name) as dest):
        db.backup(dest)

    def absent(app, hwnd, menu, capture):
        grid.wait_for(app, "C major · 8B")
        capture("no-analysis")
        assert any(row["name"].startswith("Part 2 · Paused, ") and "C major · 8B" in row["name"]
                   and "Unknown" not in row["name"] for row in grid.named_controls(hwnd))

    assert session("absent", absent, 1, .55)[0] == 1

    def short_tempo(app, hwnd, menu, capture):
        menu(.75)
        _, point = grid.wait_for(app, "Correct Beatgrid", role="MenuItem")
        grid.hover(hwnd, point.x, point.y)
        previous = grid.saved(profile)
        grid.click(app, "Set 120 BPM", role="MenuItem")
        grid.until(lambda: grid.saved(profile) != previous)
        timing = json.loads(grid.saved(profile)[0][2])["grid"]
        frames = timing["sections"][0]["frames"]
        assert 2 <= len(frames) <= 4 and frames[1] - frames[0] == 22050

    def retime(app, hwnd, menu, capture, *, bpm):
        # Two pulses fit in this chapter. After reopening, the second
        # pulse must be able to move past its old position.
        previous = grid.saved(profile)
        section = json.loads(previous[0][2])["grid"]["sections"][0]
        grid.click(app, "Beatgrid tempo", role="Spinner")
        grid.wait_for(app, "Beatgrid tempo", role="Edit")
        type_text(hwnd, str(bpm))
        press(hwnd, 0x0D)
        grid.until(lambda: grid.saved(profile) != previous)
        updated = json.loads(grid.saved(profile)[0][2])["grid"]["sections"][0]
        frames = updated["frames"]
        assert len(frames) == 2 and frames[0] == section["frames"][0]
        assert frames[1] - frames[0] == round(44100 * 60 / bpm)
        assert 74.2 <= frames[0] / 44100 < frames[1] / 44100 < 76.2
        assert updated["edit_range"] == section["edit_range"]

    def reopened(app, hwnd, menu, capture):
        grid.wait_for(app, "C major · 8B")
        grid.until(lambda: any(row["name"].startswith("Part 2 · Paused, 55.00, C major · 8B")
                               for row in grid.named_controls(hwnd)))
        grid.click(app, "Analysis for Part 2", role="Button")
        grid.wait_for(app, "55.00 BPM · C major · 8B")
        grid.wait_for(app, "Beats and key · Not analyzed")
        capture("authored-tempo")

    assert session("short-tempo", short_tempo, 1, .55)[0] == 1
    for bpm in (60, 55):
        def change(app, hwnd, menu, capture, target=bpm):
            retime(app, hwnd, menu, capture, bpm=target)
        assert session(f"tempo-{bpm}", change, 1, .005)[0] == 1
    layouts = ws["layout"]["center"]["children"][0]["children"][0]["info"]["panel"]["state"]["layouts"]
    # Keep both the tempo editor and the Analysis column visible.
    for layout in layouts.values():
        layout["columns"] = [dict(field=f, width=w, pin="None") for f, w in
                             (("Title", 121), ("Bpm", 78), ("Key", 138), ("Analysis", 127))]
    assert session("reopened", reopened, 1, .55)[0] == 1
    database = profile / "dekzer-analysis.sqlite3"
    with sqlite3.connect(f"{database.as_uri()}?mode=ro", uri=True) as db:
        assert not db.execute("SELECT 1 FROM jobs WHERE engine='music'").fetchone()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--worker", action="store_true")
    args = parser.parse_args()
    root = args.output.resolve()
    if not args.worker:
        root.mkdir(exist_ok=False, parents=True)
        grid.run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 600)
        return
    try:
        inspect(args.exe.resolve(strict=True), args.source.resolve(strict=True), root)
    except Exception:
        (root / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
        raise


if __name__ == "__main__":
    main()
