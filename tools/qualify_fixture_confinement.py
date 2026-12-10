"""Prove that silent qualification never falls back to personal media.

Each case starts the qualification player on a private desktop with a
disposable profile folder that holds one sentinel recording. A missing, malformed or stale workspace, and one whose
browser was saved on a folder outside the profile, must all open that
folder. A sibling folder outside it must never appear. Invocations without
an isolated profile, or with a fixture root that does not exist, must be
refused before a window opens. Nothing outside the output folder is read.
"""
import argparse
import json
import os
import subprocess
import sys
import traceback
import wave
from pathlib import Path

from capture_music_presentation import settings
from private_desktop import run, verify_worker
from qualify_music_browser import close, launch, wait_for
from qualify_spectrum import control_centers
from ui_automation import MissingControl
from workspace_layout import LAYOUT_VERSION

ROOT_NAME = "Confinement Root"
SENTINEL = "Confinement Sentinel"
OUTSIDE_NAME = "Outside Sentinel"


def sentinel(folder, title):
    folder.mkdir(parents=True)
    with wave.open(str(folder / f"{title}.wav"), "wb") as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(8000)
        audio.writeframes(b"\0\0" * 8000)


def refused(exe, env, message):
    done = subprocess.run([exe, "--qualify-silent"], env=env, capture_output=True, timeout=30)
    stderr = done.stderr.decode("utf-8", "replace")
    assert done.returncode == 2 and message in stderr, (done.returncode, stderr)
    return stderr.strip()


def opens_fixture(exe, profile, workspace):
    path = profile / "workspace-v1.json"
    if workspace is None:
        path.unlink(missing_ok=True)
    else:
        path.write_text(workspace, encoding="utf-8")
    process = launch(exe, profile)
    try:
        hwnd, _ = wait_for(process, SENTINEL, timeout=25)
        try:
            control_centers(hwnd, [OUTSIDE_NAME])
        except MissingControl:
            return True
        raise AssertionError("A folder outside the fixture root appeared")
    finally:
        close(process)


def journey(exe, output):
    verify_worker()
    profile = output / ROOT_NAME
    outside = output / OUTSIDE_NAME
    sentinel(profile, SENTINEL)
    sentinel(outside, "Outside Sentinel")
    clean = {k: v for k, v in os.environ.items()
             if k not in ("DEKZER_PROFILE_DIR", "DEKZER_QUALIFY_FIXTURE_ROOT")}
    result = dict(
        executable=str(exe),
        refused_without_profile=refused(exe, clean, "requires DEKZER_PROFILE_DIR"),
        refused_missing_fixture_root=refused(
            exe, dict(clean, DEKZER_PROFILE_DIR=str(profile),
                      DEKZER_QUALIFY_FIXTURE_ROOT=str(output / "missing")),
            "DEKZER_QUALIFY_FIXTURE_ROOT must name an existing folder"),
    )
    stale = settings(dict(location=dict(Library=None), mode="tracks"), {})
    stale["layout"]["version"] = LAYOUT_VERSION - 1
    external = settings(dict(location=dict(Folder=str(outside)), mode="tracks"), {})
    external["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]["folder"] = str(outside)
    cases = dict(missing=None, malformed="{ not a workspace", stale_layout=json.dumps(stale),
                 outside_folder=json.dumps(external))
    result["opened_fixture"] = {name: opens_fixture(exe, profile, workspace)
                                for name, workspace in cases.items()}
    log = (profile / "native.log").read_text(encoding="utf-8", errors="replace")
    assert "Qualification dropped saved browser places outside the fixture root" in log, log[-2000:]
    result["dropped_outside_state_noted"] = True
    (output / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")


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
            (args.output / "qualification-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.output),
             "--worker"], 300)
