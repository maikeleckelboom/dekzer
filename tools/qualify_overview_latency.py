"""Drive the release qualification player at 240 Hz on an isolated Windows desktop."""
import argparse
from bisect import bisect_right
import csv
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
import traceback
from threading import Event, Thread

from benchmark_analysis import load_arguments, load_sample, seed_load
from private_desktop import run, verify_worker
from qualify_markers import add_at_pointer, saved_rows
from qualify_music_browser import click, close, launch, wait_for
from qualify_spectrum import print_window, screenshot, user32
from qualify_waveform import counter_frequency, drive, performance_counter, percentiles, settings, wheel
from qualify_waveform_scrub import has_capture
from qualify_waveform_transport import NativePlayer, real, wait_for as until
from qualify_waveform_zoom import client_offset


def activate(hwnd):
    """Activate the authorized test window under Windows foreground locking."""
    user32.GetForegroundWindow.restype = wintypes.HWND
    if user32.GetForegroundWindow() == hwnd:
        return
    caller = ctypes.windll.kernel32.GetCurrentThreadId()
    foreground = user32.GetWindowThreadProcessId(user32.GetForegroundWindow(), None)
    attached = foreground != caller and user32.AttachThreadInput(caller, foreground, True)
    try:
        user32.BringWindowToTop(hwnd)
        user32.SetForegroundWindow(hwnd)
    finally:
        if attached:
            user32.AttachThreadInput(caller, foreground, False)
    if user32.GetForegroundWindow() != hwnd:
        user32.SwitchToThisWindow(hwnd, True)


def composed_samples(rows, events, down, up, tick_ms, movements=None):
    observed = [r for r in rows if down <= r[0] < up]
    grab = None
    latencies, times = [], []
    previous_x = None
    previous_event = -1
    for qpc, _, foreground, x in observed:
        if not foreground or x < 0 or x == previous_x:
            continue
        previous_x = x
        # Both painters register the line within one physical column of input.
        eligible = [(abs(x - event_x), -i, at) for i, (at, event_x, _) in enumerate(events)
                    if i > previous_event and at <= qpc and abs(x - event_x) <= 1]
        if not eligible:
            continue
        _, index, posted = min(eligible)
        previous_event = -index
        if previous_event == 0:
            grab = (qpc - posted) * tick_ms
        else:
            latencies.append((qpc - posted) * tick_ms)
            times.append(qpc)
    if movements is not None:
        movements.extend(latencies)
    gaps = [(b - a) * tick_ms for a, b in zip(times, times[1:])]
    return dict(observed_positions=len(times), grab_ms=grab, move_ms=percentiles(latencies),
                interval_ms=percentiles(gaps), gaps_over_8_5ms=sum(v > 8.5 for v in gaps),
                foreground_lost=sum(not r[2] for r in observed),
                accumulated_updates=sum(max(0, r[1] - 1) for r in observed))


def summarize(out):
    profile = json.loads((out / "phases.json").read_text())
    with (out / "inputs.csv").open(newline="") as file:
        inputs = [(int(r["qpc"]), int(r["x"]), int(r["message"])) for r in csv.DictReader(file)]
    with (out / "stages.csv").open(newline="") as file:
        rows = sorted((int(r["qpc"]), r["stage"], int(r["value"]), int(r["detail"]), int(r["frame"]),
                       int(r["ticks"])) for r in csv.DictReader(file) if all(r.values()))
    tick_ms = 1000 / profile["frequency"]
    desktop = []
    if (out / "composed.csv").exists():
        with (out / "composed.csv").open(newline="") as file:
            desktop = [tuple(int(r[key]) for key in ("qpc", "accumulated", "foreground", "x"))
                       for r in csv.DictReader(file)]
    result = {}
    for phase in profile["phases"]:
        down, up = phase["down"], phase["up"]
        events = [r for r in inputs if down <= r[0] < up]
        times = [r[0] for r in events]
        by_x = {}
        for i, (qpc, x, _) in enumerate(events):
            by_x.setdefault(x, []).append((qpc, i))
        stages = [r for r in rows if down <= r[0] < up]
        presents = {r[4]: r[0] for r in rows if down <= r[0] < up + 200 / tick_ms and r[1] == "present"}
        next_input = 0
        last_preview = None
        painted, latency, depth, grab = [], [], [], None
        accepted = []
        for qpc, label, value, _, frame, _ in stages:
            if label not in ("wave_overview_input", "wave_overview_preview"):
                continue
            x = round(profile["left"] + real(value) * profile["width"])
            matches = by_x.get(x, ())
            match = bisect_right(matches, (qpc, len(events))) - 1
            if match < 0:
                continue
            posted, i = matches[match]
            if label == "wave_overview_input":
                next_input = max(next_input, i + 1)
                depth.append(bisect_right(times, qpc) - next_input)
                accepted.append((qpc - posted) * tick_ms)
            elif (submit := presents.get(frame)) is not None and submit >= qpc:
                if i == 0 and grab is None:
                    grab = (submit - posted) * tick_ms
                if i > 0 and i != last_preview:
                    # Several callbacks can update the same native frame.
                    if painted and submit == painted[-1]:
                        latency.pop()
                        painted.pop()
                    painted.append(submit)
                    latency.append((submit - posted) * tick_ms)
                    last_preview = i
        gaps = [(b - a) * tick_ms for a, b in zip(painted, painted[1:])]
        commits = [r for r in rows if up <= r[0] < up + 320 / tick_ms and r[1] == "wave_program_commit"]
        camera = next((r for r in stages if r[1] == "wave_overview_grab_camera"), None)
        destination = next((r for r in rows if up <= r[0] < up + 320 / tick_ms
                            and r[1] == "wave_overview_release"), None)
        final_error = None
        if camera and destination:
            released_x = next(x for at, x, _ in inputs if at == up)
            fraction = min(1., max(0., (released_x - profile["left"]) / profile["width"]))
            span = real(camera[3])
            expected = real(camera[2]) + span * fraction
            final_error = abs(real(destination[2]) - expected) * profile["width"] / span
        # A new normal voice identifies the post-seek callback on the silent route.
        old_voice = next((r[2] for r in reversed(rows) if r[0] < up and r[1] == "audio_commit"), 0)
        audio = next((r for r in rows if commits and up <= r[0] < up + 320 / tick_ms
                      and r[1] == "audio_commit" and r[2] > old_voice), None)
        result[phase["name"]] = dict(posted_moves=len(events)-1, matched_present_calls=len(painted),
            grab_to_present_ms=grab, move_to_present_ms=percentiles(latency), preview_interval_ms=percentiles(gaps),
            gaps_over_8_5ms=sum(v > 8.5 for v in gaps), max_input_lag_events=max(depth, default=None),
            release_to_commit_ms=(commits[0][0]-up)*tick_ms if commits else None,
            release_to_audio_block_ms=(audio[0]-up)*tick_ms if audio else None,
            release_projection_error_px=final_error,
            player_renders=sum(r[1] == "player_render" for r in stages),
            gpui_draw_ms=percentiles([r[5]*tick_ms for r in stages if r[1] == "gpui_draw"]),
            input_to_application_ms=percentiles(accepted),
            during_gesture_seeks=sum(r[1] == "wave_program_commit" for r in stages))
        if desktop:
            result[phase["name"]]["composed_pixels"] = composed_samples(desktop, events, down, up, tick_ms)
    (out / "summary.json").write_text(json.dumps(result, indent=2))
    return result


def measure(args):
    foreground = args.foreground_probe is not None
    if not foreground:
        verify_worker()
    out = args.output
    personal = (Path(os.environ["LOCALAPPDATA"]) / "Dekzer").resolve()
    fixtures = [out]
    if args.warm_profile:
        fixtures.append(args.warm_profile.resolve())
    if any(path == personal or personal in path.parents for path in fixtures):
        raise ValueError("Overview qualification requires isolated profiles")
    out.mkdir(parents=True, exist_ok=False)
    stages = out / "stages.csv"
    os.environ.update(DEKZER_PRESENTATION_STAGES=str(stages), DEKZER_PLAYBACK_TRACE=str(out / "trace.csv"),
                      DEKZER_DXGI_TRACE=str(out / "frames.csv"))
    config = settings(args.source, 1)
    config.update(full_cd=args.disc, workspace=dict(overview_height=73),
                  collection=dict(mode="tracks", subfolders=[]))
    if args.warm_profile is not None:
        # A closed qualification fixture provides identical cue rows and disk
        # evidence to both foreground builds.
        seed = args.warm_profile.resolve(strict=True)
        if not (seed / "phases.json").is_file() or not (seed / "stages.csv").is_file():
            raise ValueError("A previous overview qualification profile is required")
        shutil.copytree(seed / "Cache", out / "Cache")
        for name in ("library.sqlite3", "identities.sqlite3"):
            with sqlite3.connect((seed / name).as_uri() + "?mode=ro", uri=True) as src:
                with sqlite3.connect(out / name) as dst:
                    src.backup(dst)
    seed_load(args)
    previous_window = user32.GetForegroundWindow() if foreground else None
    probe = None
    hwnd = None
    if foreground:
        (out / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
        with (out / "native.log").open("wb") as log:
            app = subprocess.Popen([args.exe, "--qualify-silent", args.source],
                                   env=dict(os.environ, DEKZER_PROFILE_DIR=str(out)),
                                   stdout=log, stderr=log)
    else:
        app = launch(args.exe, out, config, source=args.source)
    inputs, phases = [], []
    try:
        hwnd = wait_for(app)
        player = NativePlayer(hwnd, stages)
        lane = "wave_compact_disc" if args.disc else "wave_compact_track"
        until(lambda: player.stage("wave_deck_position") or None, "a playable source")
        left, width = player.bounds()
        y = player.client.bottom - round(23 * player.dpi)
        if foreground:
            activate(hwnd)
            until(lambda: user32.GetForegroundWindow() == hwnd, "foreground test window")
            with (out / "probe.log").open("wb") as log:
                probe = subprocess.Popen([args.foreground_probe, str(hwnd), str(left), str(width),
                                          str(y), out / "composed.csv"], stdout=log, stderr=log,
                                         creationflags=subprocess.CREATE_NO_WINDOW)
            until(lambda: (out / "composed.csv").exists() or probe.poll() is not None,
                  "desktop duplication readiness")
            assert probe.poll() is None, "Desktop Duplication failed"

        def post(message, x, height):
            qpc = performance_counter()
            position = ((height & 0xffff) << 16) | (x & 0xffff)
            if not user32.PostMessageW(hwnd, message, int(message != 0x202), position):
                raise OSError("Could not post pointer input")
            inputs.append((qpc, message, x, height))
            return qpc

        overlaps = {}

        def gesture(name, start, end, rate=240, count=360):
            if foreground and user32.GetForegroundWindow() != hwnd:
                raise RuntimeError("The test player lost foreground focus")
            def x_at(f):
                return round(left + f * width)
            down = post(0x201, x_at(start), y)
            time.sleep(.09)
            captured = has_capture(hwnd)
            # Reverse twice, cross the lane's upper edge, end on a coordinate
            # that was never sent in a move. Posting avoids self-pacing on the UI.
            def move(i):
                leg, step = divmod(i, count // 3)
                waypoints = [start, .89, .14, .72]
                f = waypoints[leg] + (waypoints[leg + 1] - waypoints[leg]) * (step + 1) / (count // 3)
                post(0x200, x_at(f), y - (round(160 * player.dpi) if leg == 1 else 0))
            samples = []
            stop = Event()
            def sample():
                while not stop.wait(.075):
                    samples.append((performance_counter(), load_sample(args), performance_counter()))
            sampling = args.analysis_tracks and count >= 360
            if sampling:
                worker = Thread(target=sample)
                worker.start()
            try:
                drive(rate, count / rate, move)
                release = post(0x202, x_at(end), y)
            finally:
                stop.set()
                if sampling:
                    worker.join()
            if sampling:
                samples = [s for s in samples if down <= s[0] <= s[2] <= release]
                overlaps[name] = samples
                (out / "analysis-overlap.json").write_text(json.dumps(overlaps))
                progress = {}
                for _, jobs, _ in samples:
                    for job, completed in jobs:
                        progress.setdefault(job, set()).add(completed)
                assert any(len(values) > 1 for values in progress.values()), f"No analysis progress observed during {name}"
            phases.append(dict(name=name, down=down, up=release, captured=captured))
            time.sleep(.35)

        if not foreground:
            gesture("cold-playing", .19, .45)
        click(app, "Pause")
        wait_for(app, "Play")
        if args.cues and args.warm_profile is not None:
            assert len(saved_rows(out / "library.sqlite3")) == 3, "Expected three seeded cue points"
        elif args.cues:
            for i, f in enumerate((.31, .45, .68), 1):
                add_at_pointer(app, player, round(left + width * f))
                until(lambda: len(saved_rows(out / "library.sqlite3")) == i, "the saved cue")
        until(lambda: player.stage(lane) or None, "the overview scope")
        gesture("fitted-paused", .22, .53)
        last = phases[-1]
        expect = (round(left + .53 * width) - left) / width
        until(lambda: any(abs(real(r[3]) - expect) * width < .05 for r in player.stage(lane, last["up"])),
              "the exact final fitted pointer destination")
        if foreground and args.cues:
            # Start follow at a saved cue so its overlay is visible under zoom.
            cue_x = round(left + .45 * width)
            post(0x201, cue_x, y)
            released = post(0x202, cue_x, y)
            until(lambda: any(abs(real(r[3]) * width + left - cue_x) < .05
                              for r in player.stage(lane, released)), "the cue neighborhood")
        for _ in range(13):
            wheel(hwnd, .5, .98, 240)
        until(lambda: real(player.stage("wave_compact_camera")[-1][4]) < .02, "deep zoom")
        click(app, "Play")
        wait_for(app, "Pause")
        gesture("zoomed-following", .21, .62)
        if foreground:
            click(app, "Pause")
            wait_for(app, "Play")
            for i in range(6):
                gesture(f"regrab-{i}", .28 + .03 * i, .65 - .02 * i, count=12)
            return
        wheel(hwnd, .64, .98, -120, horizontal=True)
        wait_for(app, "Follow playback in overview")
        gesture("zoomed-inspecting", .73, .41)
        click(app, "Pause")
        wait_for(app, "Play")
        for i in range(3):
            gesture(f"short-{i}", .28 + .02 * i, .66 - .02 * i, count=6)

        # Verify the actual rendered seek line independently of event counts.
        # PrintWindow readback has its own cost. Keep it outside the pacing run.
        dx, dy = client_offset(hwnd)
        samples = []
        def find_line(x):
            image = print_window(hwnd)
            now = performance_counter()
            for col in range(x + dx - 2, x + dx + 4):
                if all(max(abs(a - b) for a, b in zip(image.getpixel((col, y + dy + delta)),
                                                       (216, 173, 92))) < 14 for delta in (-5, 0, 5)):
                    return now, image
            return None

        for message, fraction in [(0x201, .32), (0x200, .78), (0x200, .46)]:
            x = round(left + width * fraction)
            posted = post(message, x, y)
            deadline = time.monotonic() + 1
            observed = None
            while time.monotonic() < deadline and observed is None:
                observed = find_line(x)
            samples.append((observed[0] - posted) * 1000 / counter_frequency() if observed else None)
            if observed:
                observed[1].save(out / "held.png")
        post(0x202, x, y)
        (out / "readback.json").write_text(json.dumps(samples))
        screenshot(hwnd, out / "settled.png")

        # Competing releases can arrive before the first transport snapshot.
        # Keep this check after the timing runs so it cannot hide their evidence.
        position = (y << 16) | x
        user32.SendMessageW(hwnd, 0x204, 2, position)
        user32.SendMessageW(hwnd, 0x205, 0, position)
        click(app, "Fit Overview", role="MenuItem")
        until(lambda: real(player.stage("wave_compact_camera")[-1][4]) == 1, "fit")
        for delay in (.025, 0.):
            for f in (.12, .83):
                x = round(left + f * width)
                post(0x201, x - 5, y)
                post(0x200, x + 7, y)
                if f == .83:
                    time.sleep(delay)
                last = post(0x202, x, y)
            until(lambda: any(abs(real(r[3]) * width + left - x) < .05 for r in player.stage(lane, last)),
                  "the last of two rapid seeks")
        # Lose native capture while stationary. A late release must be inert.
        canceled = post(0x201, round(left + width * .27), y)
        until(lambda: has_capture(hwnd), "native capture")
        user32.SendMessageW(hwnd, 0x001f, 0, 0)
        post(0x202, round(left + width * .74), y)
        until(lambda: player.stage(lane, canceled) or None, "cleared seek preview")
        assert not player.stage("wave_program_commit", canceled), "capture loss committed a seek"
        # The release outside the window owns the final clamped coordinate.
        post(0x201, round(left + width * .34), y)
        post(0x200, -15, y - 100)
        last = post(0x202, -20, y - 110)
        until(lambda: any(real(r[3]) == 0. for r in player.stage(lane, last)), "captured seek to the start")
        if args.next_file_at is not None:
            # Start a few seconds before a known authored file boundary. Hold
            # beyond the normal voice change and release in a later chapter.
            x = round(left + width * args.next_file_at) - 10
            post(0x201, x, y)
            released = post(0x202, x, y)
            until(lambda: any(abs(left + real(r[3]) * width - x) < .05
                              for r in player.stage(lane, released)), "the pre-boundary position")
            old_voice = max((r[3] for r in player.stage("audio_commit")), default=0)
            play = performance_counter()
            click(app, "Play")
            voice = until(lambda: next((r[3] for r in player.stage("audio_commit", play)
                                        if r[3] > old_voice), None), "the pre-boundary voice")
            down = post(0x201, round(left + .33 * width), y)
            until(lambda: has_capture(hwnd), "the held Full CD gesture")
            until(lambda: any(r[3] > voice for r in player.stage("audio_commit", down)),
                  "the next file's voice during the hold")
            assert has_capture(hwnd), "A natural file change dropped capture"
            post(0x200, round(left + .72 * width), y)
            up = post(0x202, round(left + .83 * width), y)
            until(lambda: player.stage("wave_program_commit", up) or None, "release after a file transition")
            until(lambda: any(abs(real(r[3]) - .83) * width < 2 for r in player.stage(lane, up)),
                  "the intended CD position after the file transition")
            (out / "file-transition.json").write_text(json.dumps(dict(down=down, up=up, capture=True)))
    except Exception:
        (out / "failure.txt").write_text(traceback.format_exc())
        raise
    finally:
        with (out / "inputs.csv").open("w", newline="") as out_csv:
            writer = csv.writer(out_csv)
            writer.writerow(("qpc", "message", "x", "y"))
            writer.writerows(inputs)
        if phases:
            (out / "phases.json").write_text(json.dumps(dict(frequency=counter_frequency(), phases=phases,
                dpi=round(player.dpi * 96), left=left, width=width), indent=2))
        restore = foreground and user32.GetForegroundWindow() == hwnd
        close(app)
        if restore and previous_window and user32.IsWindow(previous_window):
            activate(previous_window)
        if probe:
            if probe.wait(timeout=5) != 0:
                raise RuntimeError("Desktop Duplication did not finish")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("source", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--disc", action="store_true")
    parser.add_argument("--next-file-at", type=float, help="Fitted fraction of an authored file transition")
    parser.add_argument("--cues", action="store_true")
    parser.add_argument("--warm-profile", type=Path, help="Reuse a prior qualification fixture's disk cache and cues")
    parser.add_argument("--foreground-probe", type=lambda p: Path(p).resolve(strict=True),
                        help="Brief authorized foreground run with the composed-pixel probe")
    parser.add_argument("--desktop-worker", action="store_true", help=argparse.SUPPRESS)
    load_arguments(parser)
    args = parser.parse_args()
    if args.desktop_worker:
        measure(args)
    else:
        try:
            if args.foreground_probe:
                measure(args)
            else:
                run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--desktop-worker"], 180)
        finally:
            if (args.output / "phases.json").is_file():
                report = summarize(args.output)
        for name, phase in report.items():
            assert phase["during_gesture_seeks"] == 0, name
            assert phase["release_to_commit_ms"] is not None, f"{name}: release did not commit"
            error = phase["release_projection_error_px"]
            assert error is None or error < .05, f"{name}: release drifted {error} pixels"
        phases = json.loads((args.output / "phases.json").read_text())["phases"]
        assert all(p["captured"] for p in phases), "A waveform press failed to retain capture"
        if not args.foreground_probe:
            assert all(json.loads((args.output / "readback.json").read_text())), "A posted position never appeared"
