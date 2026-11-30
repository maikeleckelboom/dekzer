"""Exercise optional thumbnails, cache reuse, replacement, and the compact camera on a private desktop."""
import argparse
import csv
import json
import math
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback
import wave
from array import array
from collections import Counter

from capture_music_presentation import settings
from capture_reference_workspaces import capture, resize
from private_desktop import run
from qualify_spectrum import click_control, user32
from qualify_music_browser import close, right_click, wait_for
from qualify_waveform import performance_counter, screen_point, wheel
from qualify_waveform_transport import NativePlayer, fixture, real, wait_for as until


def recording(path, variant):
    rate = 16000
    with wave.open(str(path), "wb") as out:
        out.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        samples = array("h", (round(23000 * abs(math.sin(variant + 3 * i / rate)) ** 5
                                    * math.sin(0.12 * i)) for i in range(rate * 2)))
        out.writeframes(samples.tobytes())


def rows(database):
    if not database.exists():
        return []
    with sqlite3.connect(database) as db:
        if not db.execute("SELECT 1 FROM sqlite_master WHERE name='wave_thumbnails'").fetchone():
            return []
        return list(db.execute("SELECT path,first,end,modified,length(data) FROM wave_thumbnails ORDER BY path,first"))


def camera(player, since, accepts):
    def changed():
        for row in reversed(player.stage("wave_compact_camera", since)):
            first, span = real(row[3]), real(row[4])
            if accepts(first, span):
                return first, span
    return until(changed, "the requested compact camera")


def journey(exe, output):
    folder = output / "Recordings"
    cue, _ = fixture(folder, "single")
    patterns = [output / f"pattern-{i}.wav" for i in range(6)]
    for variant, path in enumerate(patterns):
        recording(path, variant * 0.4)
    for index in range(256):
        os.link(patterns[index % len(patterns)], folder / f"Piece {index:03}.wav")
    cols = dict(columns=[dict(field=name, width=width) for name, width in
                         (("Title", 240), ("Waveform", 170), ("Artist", 140), ("Length", 80))])
    database = output / "Cache" / "music-cache-v2.sqlite3"
    report = {}
    for phase in ("cold", "warm", "replacement", "grouped"):
        config = settings(dict(location=dict(Folder=str(folder)), mode="tracks"), dict(grouped=phase == "grouped"))
        state = config["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]
        state["layouts"] = dict(version=3, mixed=cols, disc=cols, playlist=cols)
        (output / "workspace-v1.json").write_text(json.dumps(config), encoding="utf-8")
        stages = output / f"{phase}-stages.csv"
        env = dict(os.environ, DISQRO_PROFILE_DIR=str(output), DISQRO_PRESENTATION_STAGES=str(stages),
                   DISQRO_PLAYBACK_TRACE=str(output / f"{phase}-audio.csv"))
        if phase == "replacement":
            replaced = folder / "Piece 000.wav"
            temp = output / "changed.wav"
            recording(temp, 2)
            temp.replace(replaced)
        command = [exe, "--qualify-silent"]
        with (output / f"{phase}.log").open("wb") as log:
            app = subprocess.Popen(command, env=env, stdout=log, stderr=log)
        hwnd = None
        try:
            hwnd = wait_for(app)
            resize(hwnd, 1440, 900)
            until(lambda: len(rows(database)) >= 5, "five persisted visible thumbnails")
            player = NativePlayer(hwnd, stages)
            event = "thumbnail_cached" if phase in ("warm", "grouped") else "thumbnail_measured"
            until(lambda: player.stage(event) or None, event)
            wait_for(app, "Waveform ready")
            if phase == "warm":
                assert not player.stage("thumbnail_measured")
            capture(hwnd, output / f"{phase}.png")
            if phase == "cold":
                wait_for(app, "Chapter Alpha")
                point = player.control("Chapter Alpha")
                click_control(hwnd, point)
                click_control(hwnd, point)
                until(lambda: player.stage("wave_compact_cursor") or None, "active chapter cursor")

                left, width = player.bounds()
                assert width > player.client.right / 4, (left, width)
                x = (left + width * 0.65) / player.client.right
                y = 1 - 29 * player.dpi / player.client.bottom
                location = (int(y * player.client.bottom) << 16) | int(x * player.client.right)
                user32.SendMessageW(hwnd, 0x200, 0, location)
                start = performance_counter()
                wheel(hwnd, x, y, 120)
                first, span = camera(player, start, lambda _, span: 0 < span < 1)
                assert abs(first + span * 0.65 - 0.65) < 0.01
                start = performance_counter()
                wheel(hwnd, x, y, 120, horizontal=True)
                panned = camera(player, start, lambda origin, s: abs(origin - first) > 0.001 and abs(s - span) < 1e-6)
                capture(hwnd, output / "inspection.png")
                def menu(label):
                    right_click(hwnd, screen_point(hwnd, x, y))
                    player.click(label)

                start = performance_counter()
                menu("Follow Playback")
                followed = camera(player, start, lambda origin, s: abs(origin - panned[0]) > 0.001 and abs(s - span) < 1e-6)
                start = performance_counter()
                menu("Fit Overview")
                camera(player, start, lambda origin, s: origin == 0 and s == 1)
                player.click("Full CD")
                until(lambda: player.stage("wave_compact_disc") or None, "full CD strip")
                player.click("Pause")
                start = performance_counter()
                user32.SendMessageW(hwnd, 0x200, 0, location)
                for _ in range(32):
                    wheel(hwnd, x, y, 120)
                deep = camera(player, start, lambda _, s: 0 < s <= 33 / (60 * 48000))
                until(lambda: any(row[3] > 0 for row in player.stage("wave_residency_pcm", start)),
                      "decoded PCM in the CUE chapter under inspection")
                capture(hwnd, output / "chapter-trace.png")
                menu("Fit Overview")
                report["camera"] = dict(zoom=[first, span], pan=panned, follow=followed, full_cd_deep=deep)
                for _ in range(12):
                    wheel(hwnd, 0.74, 0.54, -360)
                until(lambda: len(rows(database)) >= 20, "rescheduled visible thumbnails")
            observed = rows(database)
            report[phase] = dict(records=len(observed), largest_record=max(r[4] for r in observed),
                                 events=dict(Counter(r[2] for r in player.records() if r[2].startswith("thumbnail_"))))
            assert len(observed) < 100 and report[phase]["largest_record"] <= 2103, report
            if phase == "warm":
                assert report[phase]["events"].get("thumbnail_cached", 0) > 0
            if phase == "replacement":
                assert any(os.fsdecode(r[0]).endswith("Piece 000.wav") and r[3] == replaced.stat().st_mtime_ns for r in observed)
        except BaseException:
            if hwnd:
                capture(hwnd, output / f"{phase}-failure.png")
            raise
        finally:
            close(app)
        with (output / f"{phase}-audio.csv").open(encoding="utf-8", newline="") as file:
            audio = [r for r in csv.DictReader(file) if all(r.values())]
        assert all(int(row[key]) == 0 for row in audio for key in ("device_errors", "decode_errors", "wave_gpu_errors"))
    (output / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.output)
        except BaseException:
            (args.output / "failure.txt").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", __file__, str(args.exe), str(args.output), "--worker"], 180)

