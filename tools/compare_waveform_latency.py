"""Match posted pointer displacement to composed columns on either waveform."""
import argparse
import csv
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import time

from qualify_music_browser import click, close, wait_for
from qualify_overview_latency import activate, composed_samples
from qualify_spectrum import screenshot, user32
from qualify_waveform import counter_frequency, drive, percentiles, performance_counter, settings, wheel
from qualify_waveform_scrub import has_capture
from qualify_waveform_transport import NativePlayer, real, wait_for as until


def measure(args):
    out = args.output
    personal = (Path(os.environ["LOCALAPPDATA"]) / "Dekzer").resolve()
    for path in (out, args.seed):
        if path == personal or personal in path.parents:
            raise ValueError("An isolated qualification profile is required")
    if not (args.seed / "phases.json").is_file():
        raise ValueError("Use a closed overview qualification fixture")
    out.mkdir(parents=True, exist_ok=False)
    for name in ("library.sqlite3", "identities.sqlite3"):
        with sqlite3.connect((args.seed / name).as_uri() + "?mode=ro", uri=True) as db, sqlite3.connect(out / name) as copy:
            db.backup(copy)
    with sqlite3.connect(out / "library.sqlite3") as db:
        frame, length, color = db.execute("SELECT frame,source_frames,color FROM musical_markers ORDER BY frame LIMIT 1 OFFSET 1").fetchone()
    shutil.copytree(args.seed / "Cache", out / "Cache")
    config = settings(args.source, 2)
    config.update(full_cd=False, workspace=dict(overview_height=73), collection=dict(mode="tracks", subfolders=[]))
    (out / "workspace-v1.json").write_text(json.dumps(config))
    stages = out / "stages.csv"
    previous = user32.GetForegroundWindow()
    with (out / "native.log").open("wb") as log:
        app = subprocess.Popen([args.exe, "--qualify-silent", args.source], stdout=log, stderr=log,
            env=dict(os.environ, DEKZER_PROFILE_DIR=str(out), DEKZER_PRESENTATION_STAGES=str(stages)))
    probe = None
    phases = []
    detail = args.surface == "detail"
    try:
        hwnd = wait_for(app)
        activate(hwnd)
        player = NativePlayer(hwnd, stages)
        click(app, "Pause")
        wait_for(app, "Play")
        until(lambda: player.stage("wave_deck_position") or None, "waveform readiness")
        left, width = player.bounds()
        lane = player.client.bottom - round(23 * player.dpi)
        y = round(player.client.bottom * .27) if detail else lane
        with (out / "probe.log").open("wb") as log:
            probe = subprocess.Popen([args.probe, str(hwnd), str(round(left)), str(round(width)), str(y),
                                      out / "composed.csv", f"{color if detail else 0xd8ad5c:06x}"],
                                     stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        until(lambda: (out / "composed.csv").exists() or probe.poll() is not None, "desktop observer")
        assert probe.poll() is None
        def post(message, x, height):
            qpc = performance_counter()
            if not user32.PostMessageW(hwnd, message, int(message != 0x202), (height << 16) | x):
                raise OSError("Could not post input")
            return qpc
        # The detailed deck translates a fixed saved cue by the displacement
        # of the grip. The overview preview translates by the same displacement.
        grip = round(left + .60 * width)
        for test in ("fitted-paused", "zoomed-playing"):
            if test == "zoomed-playing":
                # Zoom both inspection surfaces at the cue neighborhood.
                for _ in range(5):
                    wheel(hwnd, .68, .27, 120)
                    wheel(hwnd, .5, .98, 120)
            for run in range(args.repeats):
                if test == "zoomed-playing" and run:
                    click(app, "Pause")
                    wait_for(app, "Play")
                # Restore Fit for the absolute setup seek. Zoom follows that
                # position for the measured run.
                if test == "zoomed-playing":
                    for _ in range(16):
                        wheel(hwnd, .5, .98, -480)
                    until(lambda: real(player.stage("wave_compact_camera")[-1][4]) >= .99999, "fitted setup camera")
                mark_x = round(left + width * frame / length) + (-1 if test == "zoomed-playing" else 1)
                post(0x201, mark_x, lane)
                up = post(0x202, mark_x, lane)
                until(lambda: player.stage("wave_program_commit", up) or None, "absolute starting position")
                if test == "zoomed-playing":
                    for _ in range(13):
                        wheel(hwnd, .5, .98, 240)
                    click(app, "Play")
                time.sleep(.045)
                activate(hwnd)
                until(lambda: user32.GetForegroundWindow() == hwnd, "foreground before grab")
                user32.SendMessageW(hwnd, 0x200, 0, (y << 16) | grip)
                down = post(0x201, grip, y)
                time.sleep(.08)
                if not has_capture(hwnd):
                    screenshot(hwnd, out / 'capture-failure.png')
                    raise RuntimeError(f'{test} run {run} lost capture at {grip},{y}, strip {left},{width}, foreground={user32.GetForegroundWindow() == hwnd}')
                inputs = [(down, grip, 0x201)]
                def move(i):
                    # Monotonic, unique columns avoid ambiguity on reversals.
                    x = grip + 3 * i + 8
                    inputs.append((post(0x200, x, y), x, 0x200))
                drive(240, .5, move)
                released = post(0x202, grip + 368, y)
                phases.append(dict(test=test, run=run, down=down, up=released, events=inputs))
                time.sleep(.09)
                if run == 0 and args.inspect:
                    post(0x201, grip, y)
                    time.sleep(.1)
                    screenshot(hwnd, out / f'{test}-held.png')
                    post(0x202, grip, y)
    finally:
        (out / "inputs.json").write_text(json.dumps(phases))
        close(app)
        if probe:
            if probe.wait(timeout=5):
                raise RuntimeError("Desktop observer failed")
        if previous and user32.IsWindow(previous):
            activate(previous)
    summarize(out, detail)


def summarize(out, detail):
    phases = json.loads((out / 'inputs.json').read_text())
    with (out / "composed.csv").open(newline="") as file:
        desktop = [tuple(map(int, row.values())) for row in csv.DictReader(file)]
    ms = 1000 / counter_frequency()
    report = []
    movement = {}
    for phase in phases:
        events = phase["events"]
        held = [x for t, _, fg, x in desktop if phase["down"] < t < events[1][0] and fg and x >= 0]
        if detail and not held:
            raise RuntimeError(f"No visible saved cue during {phase['test']} grab")
        offset = held[-1] - events[0][1] if detail else 0
        projected = [(t, x + offset, msg) for t, x, msg in events]
        result = composed_samples(desktop, projected, phase["down"], phase["up"], ms, movement.setdefault(phase['test'], []))
        # A stationary paused deck has no distinct response to measure on down.
        if detail:
            result["grab_ms"] = None
        first = next(((t - events[1][0]) * ms for t, _, fg, x in desktop
                      if events[1][0] <= t < phase["up"] and fg and x >= projected[1][1] - 1), None)
        result["first_motion_ms"] = first
        result.update(test=phase["test"], run=phase["run"])
        report.append(result)
    (out / "summary.json").write_text(json.dumps(report, indent=2))
    pooled = {test: dict(n=len(samples), move_ms=percentiles(samples),
              first_motion_ms=percentiles(r['first_motion_ms'] for r in report if r['test'] == test and r['first_motion_ms'] is not None),
              grab_ms=percentiles(r['grab_ms'] for r in report if r['test'] == test and r['grab_ms'] is not None))
              for test, samples in movement.items()}
    (out / 'pooled.json').write_text(json.dumps(pooled, indent=2))
    assert all(r["foreground_lost"] == 0 and r["observed_positions"] >= 40 for r in report), report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("exe", "source", "seed", "probe"):
        parser.add_argument(name, type=lambda s: Path(s).resolve(strict=True))
    parser.add_argument("surface", choices=("detail", "overview"))
    parser.add_argument("output", type=lambda s: Path(s).resolve())
    parser.add_argument("--inspect", action="store_true", help="save an unmeasured held frame after the first run")
    parser.add_argument("--repeats", type=int, default=4)
    measure(parser.parse_args())
