"""Time native cue activations against renderer and transport events on a private desktop."""
import argparse
import csv
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import sys
import time

from benchmark_analysis import load_arguments, load_sample, seed_load
from qualify_music_browser import register_fixture
from private_desktop import run, verify_worker
from qualify_markers import add_at_pointer, saved_rows
from qualify_music_browser import click, close, launch, wait_for
from qualify_spectrum import W, control_centers, user32
from qualify_waveform import counter_frequency, percentiles, performance_counter, settings
from qualify_waveform_transport import NativePlayer, wait_for as until


def process_cpu(app):
    fields = [ctypes.c_ulonglong() for _ in range(4)]
    if not ctypes.windll.kernel32.GetProcessTimes(ctypes.c_void_p(int(app._handle)),
            *(ctypes.byref(v) for v in fields)):
        raise ctypes.WinError()
    return (fields[2].value + fields[3].value) / 10_000_000


def process_memory(app):
    class Counters(ctypes.Structure):
        _fields_ = [("size", ctypes.c_ulong), ("faults", ctypes.c_ulong)] + [
            (key, ctypes.c_size_t) for key in ("peak_ws", "ws", "peak_paged", "paged",
                "peak_nonpaged", "nonpaged", "pagefile", "peak_pagefile", "private")]
    values = Counters()
    values.size = ctypes.sizeof(values)
    if not ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.c_void_p(int(app._handle)),
            ctypes.byref(values), values.size):
        raise ctypes.WinError()
    return dict(working_set=values.ws, peak_working_set=values.peak_ws, private_bytes=values.private)


def marker_samples(out, chosen):
    with sqlite3.connect((out / "dekzer-library.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
        rows = db.execute("""SELECT m.id,m.frame,m.sample_rate,f.path FROM musical_markers m
            JOIN tracks t ON t.id=m.track_id JOIN files f ON f.id=t.source ORDER BY m.id""").fetchall()
    result = []
    for index in chosen:
        identity, frame, rate, source = rows[index]
        # Independent decode from the beginning, bypassing codec seek indexes.
        pcm = subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-i", source,
            "-af", f"atrim=start_sample={frame}:end_sample={frame+1}", "-ac", "2", "-f", "f32le", "pipe:1"])
        result.append((identity, frame, rate, source, struct.unpack("<ff", pcm)))
    return result


def measure(args):
    verify_worker()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    stages = out / "stages.csv"
    os.environ.update(DEKZER_PRESENTATION_STAGES=str(stages), DEKZER_PLAYBACK_TRACE=str(out / "trace.csv"))
    config = settings(args.source, 2)
    config.update(show_full_program=args.disc, workspace=dict(overview_height=73), collection=dict(mode="tracks", subfolders=[]))
    seed_load(args)
    register_fixture(args.exe, out, args.source.parent)
    app = launch(args.exe, out, config, source=args.source)
    load = {}
    inputs = []
    phase_end = {}
    cpu = {}
    fractions = [.1, .84] if args.cross_source else [.21, .64]
    if args.dense:
        fractions = [(n + 1) / 22 for n in range(20)]
    chosen = [0, len(fractions) - 1]
    try:
        hwnd = wait_for(app)
        player = NativePlayer(hwnd, stages)
        click(app, "Pause")
        wait_for(app, "Play")
        click(app, "Now Playing actions")
        click(app, "Show Cue Points", role="MenuItem")
        scope = "Full CD" if args.disc else "Track"
        wait_for(app, f"{scope} · 0 cues")
        left, width = player.bounds()
        memory = {"before_creation": process_memory(app)}
        for i, fraction in enumerate(fractions, 1):
            add_at_pointer(app, player, round(left + fraction * width))
            wait_for(app, f"{scope} · {i} " + ("cue" if i == 1 else "cues"))
        # Press the cue pads by name. Full CD chapters can independently call
        # their first marker Cue 1.
        saved = saved_rows(out / "dekzer-library.sqlite3")
        labels = [saved[i][1] for i in chosen]
        if args.dense or labels[0] == labels[1]:
            # Press the cue triangles that hang from the fitted overview's upper edge.
            top, _ = player.rows()
            points = [W.POINT(round(left + width * f), round(top + 3 * player.dpi))
                      for f in (fractions[i] for i in chosen)]
        else:
            points = control_centers(hwnd, ["Play " + name for name in labels])
            for point in points:
                user32.ScreenToClient(hwnd, ctypes.byref(point))
        def trigger(i, phase):
            point = points[i]
            pos = (point.y << 16) | (point.x & 0xffff)
            at = performance_counter()
            for msg, key in [(0x200, 0), (0x201, 1), (0x202, 0)]:
                if not user32.PostMessageW(hwnd, msg, key, pos):
                    raise OSError("Could not post cue activation")
            inputs.append((at, i, phase))
            return at
        for phase in ("paused", "playing"):
            if phase == "playing":
                click(app, "Play")
                wait_for(app, "Pause")
            load[phase] = [load_sample(args)]
            before = (time.perf_counter(), process_cpu(app))
            for n in range(args.count):
                at = trigger(0 if n < args.count // 3 else n % 2, phase)
                until(lambda: player.stage("wave_program_commit", at) or None, f"{phase} cue {n}")
            time.sleep(.04)
            phase_end[phase] = performance_counter()
            cpu[phase] = (process_cpu(app) - before[1]) / (time.perf_counter() - before[0])
            load[phase].append(load_sample(args))
        if args.burst:
            load["burst"] = [load_sample(args)]
            before = (time.perf_counter(), process_cpu(app))
            for n in range(24):
                trigger(n % 2, "burst")
                time.sleep(.025)
            until(lambda: player.stage("wave_program_commit", inputs[-1][0]) or None, "final burst cue")
            time.sleep(.04)
            phase_end['burst'] = performance_counter()
            cpu['burst'] = (process_cpu(app) - before[1]) / (time.perf_counter() - before[0])
            load["burst"].append(load_sample(args))
        time.sleep(.35)
        memory["after_triggers"] = process_memory(app)
    finally:
        with (out / "inputs.csv").open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(("qpc", "cue", "phase"))
            writer.writerows(inputs)
        close(app)
    metadata = dict(analysis_load=load, phase_end=phase_end, cpu=cpu, memory=memory, chosen=chosen, fractions=fractions, width=width,
                    disc=args.disc, burst=args.burst, cross_source=args.cross_source)
    (out / "phases.json").write_text(json.dumps(metadata))
    summarize(out, inputs, metadata)
    if args.analysis_tracks:
        assert all(any(samples) for samples in load.values()), "Missing analysis overlap; inspect phases.json"


def summarize(out, inputs, metadata):
    with (out / "stages.csv").open(newline="") as stream:
        events = sorted((int(r["qpc"]), r["stage"], int(r["ticks"]), int(r["value"]),
                         int(r["detail"]), int(r["frame"])) for r in csv.DictReader(stream) if all(r.values()))
    ms = 1000 / counter_frequency()
    report, checked, cold, violations = {}, [], {}, []
    cpu = metadata["cpu"]
    chosen = metadata["chosen"]
    samples = marker_samples(out, chosen) if metadata["burst"] else None
    if metadata["cross_source"] and samples:
        assert samples[0][3] != samples[1][3], "Both cues resolved to the same physical file"
    # Join FIFO commands and actual renderer voice IDs across the whole phase.
    # A slow input handler or mix block can run after the next posted message.
    for phase, end in metadata["phase_end"].items():
        posts = [(at, cue) for at, cue, group in inputs if group == phase]
        rows = [r for r in events if posts[0][0] <= r[0] < end]
        times = report.setdefault(phase, {})
        def record(key, ticks):
            times.setdefault(key, []).append(ticks * ms)
        def stages(name):
            return [r for r in rows if r[1] == name]
        labels = ["cue_input", "cue_admit", "wave_program_commit"]
        if samples:
            labels += ["cue_switch"]
            if any(r[1] == "cue_execute" for r in events):
                labels += ["cue_execute"]
            if phase != "paused":
                labels += ["cue_pcm"]
            elif stages("cue_pcm"):
                violations.append([phase, "audio rendered while paused"])
        stages_by_label = {label: stages(label) for label in labels}
        for label, sequence in stages_by_label.items():
            if len(sequence) != len(posts):
                violations.append([phase, label, len(sequence), "expected", len(posts)])
        present = {r[5]: r[0] for r in rows if r[1] == "present"}
        render_rows = stages("wave_compact_disc" if metadata["disc"] else "wave_compact_track")
        for i, (at, cue) in enumerate(posts):
            observed = {label: rr[i] for label, rr in stages_by_label.items() if i < len(rr)}
            for label, row in observed.items():
                record("input_to_" + label, row[0] - at)
            admit = observed.get("cue_admit")
            if admit:
                record("handler_to_admit", admit[2])
                cold[phase] = cold.get(phase, 0) + int(admit[4] == 0)
            if not samples or len(observed) != len(labels):
                continue
            identity, frame, _, _, expected = samples[cue]
            dispatched = observed["cue_input"]
            switch = observed["cue_switch"]
            if dispatched[3:5] != (identity, frame) or admit[3] != identity or switch[3] != frame:
                violations.append([phase, i, "destination mismatch"])
                continue
            record("admit_to_switch", switch[0] - admit[0])
            execute = observed.get("cue_execute")
            if execute:
                if execute[4] != frame:
                    violations.append([phase, i, "incorrect mix-block destination"])
                record("switch_to_execute", execute[0] - switch[0])
            commit = observed["wave_program_commit"]
            next_commit = stages_by_label["wave_program_commit"][i+1:i+2]
            until_commit = next_commit[0][0] if next_commit else end
            fraction = metadata["fractions"][chosen[cue]]
            # Same-position retriggers have no distinct visual displacement.
            if i and posts[i-1][1] != cue:
                candidate = next((r for r in render_rows if commit[0] <= r[0] < until_commit
                    and r[4] == commit[4] and abs(struct.unpack(">d", r[3].to_bytes(8, "big"))[0] - fraction)
                    * metadata["width"] < 2 and r[5] in present), None)
                if candidate:
                    record("input_to_confirmed_scene_present", present[candidate[5]] - at)
            if phase == "paused":
                continue
            pcm = observed["cue_pcm"]
            voice = pcm[3]
            sample = next((r for r in rows if r[1] == "cue_sample" and r[0] == pcm[0] and r[3] == voice), None)
            callback = next((r for r in rows if r[1] == "audio_callback" and r[3] == voice), None)
            if pcm[4] != frame or not callback or not sample or (execute and execute[3] != voice):
                violations.append([phase, i, "incorrect renderer frame, voice, or missing sample"])
                continue
            actual = struct.unpack(">ff", sample[4].to_bytes(8, "big"))
            error = max(abs(a - b) for a,b in zip(actual, expected))
            checked.append(error)
            if error > .0001:
                violations.append([phase, i, "incorrect PCM", error])
            record("admit_to_callback", callback[0] - admit[0])
            record("callback_to_pcm", pcm[0] - callback[0])
        for row in rows:
            if row[1] in ("cue_worker_wait", "cue_verify_media", "cue_verify_catalog", "seek_reconcile", "voice_open_position"):
                record(row[1], row[2])
    report = {phase: {k: dict(n=len(v), ms=percentiles(v)) for k, v in times.items()} for phase, times in report.items()}
    with (out / "trace.csv").open(newline="") as stream:
        counters = list(csv.DictReader(stream))
    report["workload"] = dict(phase_cpu_cores=cpu, process_memory=metadata['memory'], cold_admissions=cold, validated_stereo_frames=len(checked),
        max_pcm_error=max(checked, default=None), violations=violations,
        preparation_ms=percentiles(r[2]*ms for r in events if r[1] == "cue_prepared"),
        prepared_region_bytes=sorted({r[4] for r in events if r[1] == "cue_prepared"}),
        source_rates=[] if samples is None else [s[2] for s in samples],
        callback_periods=sorted({(r[3], r[4]) for r in events if r[1] == "output_period"}),
        endpoint_latency_us=percentiles(r[3] for r in events if r[1] == "output_latency" and r[3] < 2**64-1),
        endpoint_xruns=max((r[4] for r in events if r[1] == "output_latency"), default=None),
        callback_max_permille=max((int(r["callback_max_permille"]) for r in counters), default=None),
        underruns=sum(r[1] == "cue_underrun" for r in events),
        trace_drops=sum(r[3] for r in events if r[1] == "audio_trace_dropped"))
    (out / "summary.json").write_text(json.dumps(report, indent=2))
    print(json.dumps(report))
    assert not violations, violations


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("source", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--disc", action="store_true")
    parser.add_argument("--count", type=int, default=16)
    parser.add_argument("--burst", action="store_true", help="verify every rendered cue against a linear FFmpeg decode")
    parser.add_argument("--cross-source", action="store_true")
    parser.add_argument("--dense", action="store_true")
    load_arguments(parser)
    parser.add_argument("--desktop-worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.desktop_worker:
        measure(args)
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--desktop-worker"], 360)
