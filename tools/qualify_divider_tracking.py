"""Compare Win32 pointer travel with dock divider positions while the button is held."""
import argparse
import csv
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import sys
import time
import traceback
from unittest.mock import patch

import numpy as np

import capture_reference_workspaces as native
from private_desktop import run
from qualify_music_browser import click, close, launch, wait_for
from qualify_panel_constraints import control, pan_to_end
from qualify_spectrum import Memory, print_window


def counter(query):
    value = C.c_longlong()
    if not query(C.byref(value)):
        raise C.WinError()
    return value.value


def sample_motion(hwnd, start, scale):
    """Issue moves with no screen reads or UIA requests between them."""
    counter_now = C.windll.kernel32.QueryPerformanceCounter
    client = W.POINT(start.x, start.y)
    native.user32.ScreenToClient(hwnd, C.byref(client))
    native.mouse(hwnd, 0x200, start, 0)
    native.mouse(hwnd, 0x201, start, 1)
    inputs = []
    offsets = [*range(0, 64, 4), *range(64, -44, -4), *range(-44, 1, 4)]
    try:
        for offset in offsets:
            dx = round(offset * scale)
            inputs.append((counter(counter_now), client.x + dx))
            # Post independently of frame completion, as Windows does for a moving mouse.
            if not native.user32.PostMessageW(hwnd, 0x200, 1, (client.y << 16) | ((client.x + dx) & 0xffff)):
                raise C.WinError()
            time.sleep(0.012)
        time.sleep(0.12)
        end = counter(counter_now)
    finally:
        native.mouse(hwnd, 0x202, start, 0)
    return inputs, end


def motion_result(path, inputs, end):
    freq = counter(C.windll.kernel32.QueryPerformanceFrequency)
    with path.open(encoding="utf-8") as stream:
        edges = [(int(row["qpc"]), int(row["value"]), row["detail"]) for row in csv.DictReader(stream)
                 if row["stage"] == "dock_group_left" and inputs[0][0] <= int(row["qpc"]) <= end]
    # An outer edge can align several nested groups. Follow the same group
    # throughout, choosing one at the starting seam.
    group = next((node for _, x, node in edges if abs(x - inputs[0][1]) <= 2), None)
    latencies = []
    painted = []
    last_input = 0
    for tick, x, node in edges:
        if node != group or (painted and x == painted[-1]):
            continue
        painted.append(x)
        matched = next((i for i in range(len(inputs) - 1, last_input - 1, -1)
                        if inputs[i][0] <= tick and abs(x - inputs[i][1]) <= 2), None)
        if matched is None:
            raise AssertionError(f"Rendered edge {x} does not match a delivered pointer position")
        last_input = matched
        latencies.append((tick - inputs[matched][0]) * 1000 / freq)
    if len(painted) < 4 or abs(painted[-1] - inputs[-1][1]) > 2:
        raise AssertionError(f"Continuous held drag did not repaint and return: {painted}")
    intervals = np.diff([t for t, _ in inputs]) * 1000 / freq
    return dict(inputs=len(inputs), median_input_interval_ms=round(float(np.median(intervals)), 1),
                distinct_frames=len(painted), positions=painted,
                input_to_prepaint_median_ms=round(float(np.median(latencies)), 1),
                input_to_prepaint_max_ms=round(max(latencies), 1))


def painted_trace(hwnd, scale, output):
    """Read the Waveform pane's leading edge in a raw window capture before enabling UIA."""
    frame = W.RECT()
    if C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)):
        raise C.WinError()

    def seam(image):
        # The panes share one surface and a thin line parts them. In the
        # window's top row, above the headers' labels, only the line between
        # the Music Browser and Waveform panes lies in the middle of this
        # fixture.
        row = np.asarray(image)[round(6 * scale)].astype(int)
        colors, counts = np.unique(row, axis=0, return_counts=True)
        surface = colors[np.argmax(counts)]
        marked = np.any(row != surface, axis=1)
        changes = np.diff(marked.astype(int), prepend=0, append=0)
        runs = [(int(left), int(right)) for left, right in
                zip(np.flatnonzero(changes == 1), np.flatnonzero(changes == -1))
                if len(row) * 0.45 < left < len(row) * 0.72]
        lines = [left for left, right in runs if right - left <= 4 * scale]
        return lines[0] if len(runs) == 1 and lines else None

    deadline = time.monotonic() + 5
    while True:
        first = print_window(hwnd)
        initial = seam(first)
        if initial is not None:
            break
        if time.monotonic() >= deadline:
            first.save(output / "missing-seam.png")
            raise RuntimeError("Waveform pane edge missing from native capture")
    first.save(output / "press.png")
    start = W.POINT(frame.left + initial, frame.top + round(175 * scale))
    native.mouse(hwnd, 0x200, start, 0)
    native.mouse(hwnd, 0x201, start, 1)
    samples = []
    point = start
    try:
        for travel in [3, 24, -26, 42, -18, 0]:
            delta = round(travel * scale)
            point = W.POINT(start.x + delta, start.y)
            sent = time.perf_counter()
            native.mouse(hwnd, 0x200, point, 1)
            while True:
                image = print_window(hwnd)
                observed = seam(image)
                elapsed = time.perf_counter() - sent
                if observed is not None and abs(observed - initial - delta) <= 2:
                    break
                if elapsed >= 0.5:
                    break
            if travel == 42:
                image.save(output / "held.png")
            samples.append(dict(pointer=point.x, expected=initial + delta, actual=observed,
                                capture_ms=round(elapsed * 1000, 1)))
    finally:
        native.mouse(hwnd, 0x202, point, 0)
    motion = sample_motion(hwnd, start, scale)
    inputs, end = motion
    (output / "pointer.json").write_text(json.dumps(dict(qpc_and_client_x=inputs, end_qpc=end)), encoding="utf-8")
    return samples, motion


def default_docks(exe, profile, scale):
    # No layout in this disposable profile yet. The default has two explicit
    # docks and a center slot with no saved size.
    with patch.dict(os.environ, {"__COMPAT_LAYER": "DPIUNAWARE"} if scale == "100" else {}):
        process = launch(exe, profile)
    try:
        hwnd, _ = wait_for(process, "Dekzer menu")
        physical = max(native.user32.GetDpiForWindow(hwnd), native.SYSTEM_DPI) / 96
        rows = native.named_controls(hwnd)
        viewport = control(rows, "Workspace panels", "Group")
        # The browser's pane begins at its identity handle, just before its
        # location in the same header.
        location = control(rows, "Location", "Group")
        handle = max((r for r in rows if r["kind"] == "TabItem" and r["x"] < location["x"]
                      and abs(r["y"] - location["y"]) < 20 * physical), key=lambda r: r["x"])
        queue = control(rows, "Queue", "TabItem")
        left = (handle["x"] - viewport["x"]) / physical
        right = (viewport["x"] + viewport["width"] - queue["x"]) / physical
        return {"left": round(left, 2), "right": round(right, 2)}
    finally:
        close(process)


def journey(exe, fixture, output, scale):
    root, expanded = native.seed(fixture, output / "profile")
    initial = default_docks(exe, output / "profile", scale)
    layout = native.workspaces(root, expanded)["analysis"]
    stages = output / "stages.csv"
    playback = output / "playback.csv"
    env = {"DEKZER_PLAYBACK_TRACE": str(playback)}
    if scale == "native":
        env["DEKZER_PRESENTATION_STAGES"] = str(stages)
    with patch.dict(os.environ, env):
        process = native.launch(exe, output / "profile", layout, scale)
    motion = None
    result = {"traces": [], "default_dock_widths": initial}
    failures = []
    if abs(initial["left"] - 232) > 2 or abs(initial["right"] - 300) > 2:
        failures.append("default dock allocation")

    def save():
        (output / "tracking.json").write_text(json.dumps(result, indent=2), encoding="utf-8")

    try:
        hwnd = wait_for(process)
        dpi = native.resize(hwnd, 1440, 900)
        physical = max(dpi, native.SYSTEM_DPI) / 96
        result.update(window_dpi=dpi, system_dpi=native.SYSTEM_DPI)
        if dpi == native.SYSTEM_DPI:
            result["paint"], motion = painted_trace(hwnd, physical, output)
            if any(s["actual"] is None or abs(s["expected"] - s["actual"]) > 2 for s in result["paint"]):
                failures.append("painted divider")
            save()
        wait_for(process, "Opening Notes")
        native.play(process, ["Chapter 01"])
        wait_for(process, "Pause")

        def row(name):
            return control(native.named_controls(hwnd), name, "TabItem")

        def trace(case, name, axis, offsets, grip=0, floor=None, resize_held=False):
            tab = row(name)
            initial = tab[axis]
            start = initial + round(grip * physical)

            def position(at):
                if axis == "x":
                    return W.POINT(at, tab["y"] + round(80 * physical))
                return W.POINT(tab["x"] + round(120 * physical), at)

            if resize_held:
                old_width = control(native.named_controls(hwnd), "Workspace panels")["width"]
            native.mouse(hwnd, 0x200, position(start), 0)
            native.mouse(hwnd, 0x201, position(start), 1)
            samples = []
            at = start
            try:
                for i, offsets_at_sample in enumerate(offsets):
                    if resize_held and i == 1:
                        native.resize(hwnd, 1340, 900, move=False)
                        if control(native.named_controls(hwnd), "Workspace panels")["width"] >= old_width:
                            raise RuntimeError("Window did not shrink during the press")
                    moves = offsets_at_sample if isinstance(offsets_at_sample, list) else [offsets_at_sample]
                    for move in moves:
                        at = start + round(move * physical)
                        native.mouse(hwnd, 0x200, position(at), 1)
                    actual = row(name)[axis]
                    wanted = max(initial + at - start, floor) if floor is not None else initial + at - start
                    samples.append(dict(pointer=at, expected=wanted, actual=actual, error=actual - wanted))
                    if abs(actual - wanted) > 2:
                        failures.append(f"{case} move {i + 1}")
            finally:
                native.mouse(hwnd, 0x202, position(at), 0)
            result["traces"].append(dict(case=case, initial=initial, grip=grip, samples=samples))
            save()

        def seams():
            tabs = native.named_controls(hwnd)
            return [(control(tabs, name, "TabItem")["x"], control(tabs, name, "TabItem")["y"])
                    for name in ("Library", "Reference Library", "Queue", "Waveform", "Spectrogram", "Stereo Field")]

        before = seams()
        trace("slow, off-center grip", "Waveform", "x", [1, 6, 22, -18, 25, 0], grip=-2)
        # The mixed Browser column forms the left side of this handle. The
        # left dock keeps its width, so the column stops at the Music
        # Browser's minimum from its own leading edge.
        floor = row("Reference Library")["x"] + round(298 * physical)
        trace("multi-slot reversal", "Waveform", "x", [-35, [-120, -220, -260, -260], -290, -310, -260, -35, 0], floor=floor)
        trace("nested burst", "Spectrogram", "y", [[8, 40, -25, 32], [-22, 18, 0]])
        trace("nested horizontal", "Stereo Field", "x", [12, -32, 40, 0], grip=2)
        # Waveform's content minimum below the 40 px Standard header.
        wave_floor = row("Waveform")["y"] + round((108 + 40) * physical)
        trace("nested vertical minimum", "Spectrogram", "y", [-90, -140, -165, -90, 0], floor=wave_floor)
        click(process, "Hide Left Dock")
        trace("hidden leading sibling", "Waveform", "x", [12, 55, -30, 55, 0])
        click(process, "Show Left Dock")
        after = seams()
        result["round_trip_max_px"] = max(abs(a - b) for p, q in zip(before, after) for a, b in zip(p, q))
        if result["round_trip_max_px"] > 2:
            failures.append("sibling drift after round trips")
        trace("resize window while held", "Waveform", "x", [12, 35, 0], resize_held=True)

        native.resize(hwnd, 720, 900)
        viewport = control(native.named_controls(hwnd), "Workspace panels", "Group")
        pan_to_end(hwnd, viewport, physical, True)
        if row("Library")["x"] >= viewport["x"]:
            raise RuntimeError("Workspace did not scroll horizontally")
        trace("nested split in scrolled dock", "Spectrogram", "y", [4, 30, -14, 28, 0])
        # Save a deliberate edit with a sibling hidden and both axes constrained.
        native.resize(hwnd, 1440, 900)
        click(process, "Hide Left Dock")
        trace("edit with hidden dock", "Waveform", "x", [4, 28, 49])
        hidden_edge = row("Waveform")["x"]
        click(process, "Show Left Dock")
        saved_seams = seams()
        click(process, "Hide Left Dock")
        native.resize(hwnd, 720, 460)
        result["playing_after"] = native.playing(hwnd)
        if not result["playing_after"]:
            failures.append("playback after dragging")
        memory = Memory()
        memory.cb = C.sizeof(memory)
        if not C.windll.psapi.GetProcessMemoryInfo(W.HANDLE(int(process._handle)), C.byref(memory), memory.cb):
            raise C.WinError()
        result["private_mib_at_finish"] = round(memory.private / 1048576, 1)
    finally:
        save()
        close(process)
    profile = output / "profile"
    def weights():
        def visit(node):
            if "stack" in node["info"]:
                yield node["info"]["stack"]["sizes"]
            for child in node["children"]:
                yield from visit(child)
        config = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
        return list(visit(config["layout"]["center"]))
    before_restart = weights()
    with patch.dict(os.environ, {"__COMPAT_LAYER": "DPIUNAWARE"} if scale == "100" else {}):
        process = launch(exe, profile)
    try:
        hwnd = wait_for(process)
        native.resize(hwnd, 1440, 900)
        wait_for(process, "Show Left Dock")
        result["hidden_restart_error_px"] = row("Waveform")["x"] - hidden_edge
        click(process, "Show Left Dock")
        result["shown_restart_error_px"] = max(abs(a - b) for p, q in zip(saved_seams, seams()) for a, b in zip(p, q))
    finally:
        close(process)
    result["stable_saved_weights"] = weights() == before_restart
    if (abs(result["hidden_restart_error_px"]) > 2 or result["shown_restart_error_px"] > 2
            or not result["stable_saved_weights"]):
        failures.append("hidden or constrained restart")
    with playback.open(encoding="utf-8") as stream:
        ticks = list(csv.DictReader(stream))
    result["playback"] = {key: sum(int(row[key]) for row in ticks)
                          for key in ("device_errors", "decode_errors", "unchanged_ticks", "callbacks")}
    if not result["playback"]["callbacks"] or any(result["playback"][k] for k in ("device_errors", "decode_errors")):
        failures.append("audio callbacks or errors")
    if motion:
        result["motion"] = motion_result(stages, *motion)
    save()
    if failures:
        raise AssertionError(", ".join(failures))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("exe", "fixture", "output"):
        parser.add_argument(arg, type=lambda p: Path(p).resolve())
    parser.add_argument("--scale", choices=["100", "native"], default="native")
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.fixture, args.output, args.scale)
        except Exception:
            (args.output / "error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.fixture),
             str(args.output), "--scale", args.scale, "--worker"], 240)
