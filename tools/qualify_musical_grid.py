"""Exercise an indexed full recording with a known metered intro on a private desktop."""

import argparse
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import traceback

from capture_interface import hover, modified_key
from capture_reference_workspaces import named_controls
from private_desktop import run, verify_worker
from qualify_music_browser import click, close, launch, register_fixture, right_click, wait_for
from qualify_spectrum import screenshot
from qualify_waveform import screen_point, settings, wheel


def workspace(source):
    config = settings(source, 1)
    center = config["layout"]["center"]
    center["info"]["stack"]["sizes"] = [470, 770]
    browser, waveform = [tab["children"][0]["info"]["panel"] for tab in center["children"]]
    waveform["state"] = dict(grid=True, span=8.)
    layout = dict(columns=[dict(field=f, width=w, pin="None") for f, w in
                           (("Title", 196), ("Bpm", 82), ("Key", 155), ("Length", 76))], adaptive=True)
    browser["state"] = dict(current=dict(location=dict(Library=1), mode="tracks", query=""),
                            layouts=dict(mixed=layout, disc=layout, playlist=layout))
    config["volume"] = .15
    config["show_full_program"] = False
    return config


def prepare(exe, cli, output, source):
    register_fixture(exe, output, source.parent)
    env = dict(os.environ, DEKZER_PROFILE_DIR=str(output), DEKZER_ANALYSIS_TIMINGS="1")
    with (output / "analysis.log").open("wb") as log:
        for arguments in (["submit", "inspection", "music", "library"], ["run", "1"]):
            subprocess.run([cli, "analysis", *arguments], check=True, timeout=360,
                           env=env, stdout=log, stderr=log)
    status = json.loads((output / "analysis.log").read_text().splitlines()[-1])
    assert status["total"] == status["fulfilled"] > 0, status


def saved(output):
    db = output / "dekzer-library.sqlite3"
    with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as c:
        return c.execute("SELECT track_id, binding, interpretation FROM musical_corrections").fetchall()


def until(test):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if result := test():
            return result
        time.sleep(.05)
    raise RuntimeError("The expected musical edit did not commit")


def inspect(exe, output, source):
    verify_worker()
    assert not saved(output)
    os.environ["DEKZER_PLAYBACK_TRACE"] = str(output / "trace.csv")
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(output / "stages.csv")
    ws = workspace(source)
    ws["layout"]["center"]["children"][1]["children"][0]["info"]["panel"]["state"]["grid"] = False
    app = launch(exe, output, ws, source=source)
    try:
        wait_for(app, "Pause", role="Button", timeout=40)
        click(app, "Grid", role="Button")
        hwnd, _ = wait_for(app, "Beatgrid tempo", timeout=120)
        wait_for(app, "BPM")
        wait_for(app, "Key")
        click(app, "Pause", role="Button")
        wait_for(app, "Play", role="Button")

        def menu():
            right_click(hwnd, screen_point(hwnd, .66, .32))
            wait_for(app, "Next Beat", role="MenuItem")

        def capture(name):
            screenshot(hwnd, output / f"{name}.png", attempts=3)

        capture("original")
        menu()
        click(app, "Next Bar", role="MenuItem")
        wait_for(app, "Play", role="Button")
        time.sleep(.35)
        capture("next-bar")
        for _ in range(4):
            wheel(hwnd, .7, .4, 120)
        time.sleep(.4)
        capture("zoom")
        menu()
        _, point = wait_for(app, "Correct Beatgrid", role="MenuItem")
        hover(hwnd, point.x, point.y)
        wait_for(app, "Shift 5 ms Later", role="MenuItem")
        capture("timing")
        click(app, "Shift 5 ms Later", role="MenuItem")
        after = until(lambda: saved(output))
        assert len(after) == 1 and json.loads(after[0][2])["grid"]
        time.sleep(.7)
        capture("edited")
        modified_key(hwnd, 0x11, ord("Z"))
        until(lambda: not saved(output))
        time.sleep(.65)
        capture("undo")
        click(app, "Dekzer menu")
        click(app, "Redo Correct Beats and Key", role="MenuItem")
        until(lambda: saved(output) == after)
        time.sleep(.65)
        capture("redo")
        (output / "elements.json").write_text(json.dumps(named_controls(hwnd)))
    except Exception:
        if app.poll() is None:
            screenshot(wait_for(app), output / "failure.png")
        raise
    finally:
        close(app)
    assert saved(output) == after
    for key in ("DEKZER_PLAYBACK_TRACE", "DEKZER_PRESENTATION_STAGES"):
        del os.environ[key]
    app = launch(exe, output)
    try:
        hwnd, _ = wait_for(app, "Beatgrid tempo", timeout=40)
        wait_for(app, "Play", role="Button")
        capture("reopen")
        menu()
        click(app, "Restore Automatic Beats and Key", role="MenuItem")
        until(lambda: not saved(output))
        time.sleep(.7)
        capture("restored")
    finally:
        close(app)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--worker", action="store_true")
    args = parser.parse_args()
    output = args.output.resolve()
    if not args.worker:
        output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 600)
        return
    verify_worker()
    try:
        exe = args.exe.resolve(strict=True)
        source = args.source.resolve(strict=True)
        register_fixture(exe, output, source.parent)
        inspect(exe, output, source)
        database = output / "dekzer-analysis.sqlite3"
        with sqlite3.connect(f"{database.as_uri()}?mode=ro", uri=True) as db:
            assert db.execute("SELECT state, attempt FROM jobs WHERE engine='music'").fetchall() == [("ready", 1)]
    except Exception:
        (output / "failure.log").write_text(traceback.format_exc(), encoding="utf-8")
        raise


if __name__ == "__main__":
    main()
