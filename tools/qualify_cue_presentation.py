"""Measure paused cue presentation and the continuous-input control on a private desktop."""
import argparse
import csv
import ctypes
import json
import os
from collections import Counter
from pathlib import Path
import sys
import time

from capture_interface import resize
from capture_reference_workspaces import split
from qualify_music_browser import register_fixture
from private_desktop import run, verify_worker
from qualify_cue_latency import process_cpu
from qualify_markers import add_at_pointer
from qualify_music_browser import click, close, launch, panel, tabs, wait_for
from qualify_spectrum import user32
from qualify_waveform import counter_frequency, performance_counter, settings
from qualify_waveform_transport import NativePlayer


def exercise(args):
    verify_worker()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    stages = out / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    config = settings(args.source, 1)
    browser, waveform = config["layout"]["center"]["children"]
    config.update(show_full_program=False, collection=dict(mode="tracks", subfolders=[]))
    config["workspace"] = dict(overview_height=87)
    config["layout"]["center"] = split(0, [250, 560, 400], browser, waveform, tabs(panel("cue-points", 9)))
    register_fixture(args.exe, out, args.source.parent)
    app = launch(args.exe, out, config, source=args.source)
    spans = {}
    frequency = counter_frequency()
    try:
        click(app, "Pause", timeout=40)
        hwnd, _ = wait_for(app, "Play")
        dpi = resize(hwnd, 1280, 820)
        wait_for(app, "Track · 0 cues", timeout=60)
        native = NativePlayer(hwnd, stages)
        left, width = native.bounds()
        top, _ = native.rows()
        pads, triangles = [], []
        for number, fraction in enumerate((0.25, 0.6), 1):
            x = round(left + fraction * width)
            add_at_pointer(app, native, x)
            _, point = wait_for(app, f"Play Cue {number}")
            if not user32.ScreenToClient(hwnd, ctypes.byref(point)):
                raise ctypes.WinError()
            pads.append((point.x, point.y))
            triangles.append((x, round(top + 3 * native.dpi)))

        for _ in range(60):
            before = process_cpu(app)
            time.sleep(1)
            if process_cpu(app) - before < 0.1:
                break
        else:
            raise RuntimeError("The paused player did not settle")

        def measure(name, points, count=12, interval=0.08, press=False, hold=0):
            start = last = performance_counter()
            release = None
            cpu = process_cpu(app)
            for i in range(count):
                x, y = points[i % 2]
                last = performance_counter()
                messages = [(0x200, 0), (0x201, 1), (0x202, 0)] if press else [(0x200, 0)]
                for message, flags in messages:
                    if message == 0x202 and hold:
                        time.sleep(hold)
                        release = performance_counter()
                    if not user32.PostMessageW(hwnd, message, flags, (y << 16) | (x & 0xffff)):
                        raise ctypes.WinError()
                if i + 1 < count:
                    time.sleep(interval)
            time.sleep(1.3)
            end = performance_counter()
            spans[name] = dict(start=start, last_post=last, release=release, end=end,
                               cores=(process_cpu(app) - cpu) * frequency / (end - start))
        measure("idle", [], count=0)
        measure("pad_moves", pads)
        measure("pad_presses", pads, press=True)
        measure("triangle_presses", triangles, press=True)
        measure("pad_repeat", pads, press=True)
        measure("held_pad", pads, count=1, press=True, hold=0.2)
        measure("continuous_motion", pads, count=220, interval=0.004)
        wait_for(app, "Play")
    finally:
        close(app)

    with stages.open(newline="") as stream:
        events = [(int(r["qpc"]), r["stage"], int(r["detail"])) for r in csv.DictReader(stream)]
    result = {}
    for name, span in spans.items():
        phase = [(q, s, d) for q, s, d in events if span["start"] <= q <= span["end"]]
        counts = Counter(s for _, s, _ in phase)
        last = max((q for q, s, _ in phase if s == "cue_input"), default=span["last_post"])
        tail = Counter(s for q, s, _ in phase if 0.1 <= (q - last) / frequency <= 0.85)
        presents = [q for q, s, _ in phase if s == "present"]
        result[name] = dict(cores=round(span["cores"], 3), events=counts, tail=tail,
                            retained_window_frames=sum(s == "window_frame" and d == 1 for _, s, d in phase),
                            last_present_ms=round((max(presents) - last) * 1000 / frequency, 1) if presents else None)
        if span["release"]:
            result[name]["triggered_while_held"] = counts["cue_input"] == 1 and last < span["release"]
            result[name]["presented_while_held"] = any(last <= q < span["release"] for q in presents)
            result[name]["release_redrawn"] = any(q >= span["release"] and s == "gpui_draw" for q, s, _ in phase)
    (out / "summary.json").write_text(json.dumps(dict(dpi=dpi, spans=spans, phases=result), indent=2))
    held = result["held_pad"]
    assert held["triggered_while_held"] and held["presented_while_held"] and held["release_redrawn"], held
    for name in ("pad_presses", "triangle_presses", "pad_repeat"):
        counts = result[name]["events"]
        assert counts["cue_input"] == counts["cue_admit"] == counts["wave_program_commit"] == 12, (name, counts)
        assert counts["gpui_draw"] and counts["present"] and not counts["cue_pcm"], (name, counts)
        if not args.measure_only:
            # A late scene update may legitimately present. A display-rate series of
            # clean presents after the last press is the regression.
            tail = result[name]["tail"]
            assert tail["present"] - tail["gpui_draw"] <= 2, (name, tail)
    assert result["continuous_motion"]["tail"]["present"] >= 10, result["continuous_motion"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("source", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--measure-only", action="store_true", help="allow historical post-press presentation")
    parser.add_argument("--desktop-worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.desktop_worker:
        exercise(args)
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--desktop-worker"], 240)
