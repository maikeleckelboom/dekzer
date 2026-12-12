"""Exercise Analysis paging and off-page request controls on a private Windows desktop."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import traceback
import wave

from capture_interface import control_rects, press
from private_desktop import run, verify_worker
from qualify_analysis import verify_products
from qualify_identities import until
from capture_reference_workspaces import named_controls
from qualify_music_browser import click, close, launch, panel, profile, register_fixture, tabs, wait_for

from qualify_spectrum import screenshot


def real_requests(exe, output):
    music = output / "Music"
    music.mkdir()
    for n in range(50):
        with wave.open(str(music / f"Study {n:02}.wav"), "wb") as stream:
            stream.setparams((1, 2, 44100, 0, "NONE", ""))
            stream.writeframes((n + 1).to_bytes(2, "little") * 44100)
    register_fixture(exe, output, music)
    uri = (output / "dekzer-library.sqlite3").as_uri() + "?mode=ro"
    with sqlite3.connect(uri, uri=True) as db:
        tracks = db.execute("SELECT id, title FROM tracks WHERE present ORDER BY title").fetchall()
    assert len(tracks) == 50, tracks
    cli = exe.with_name("dekzer-cli.exe")
    def command(*args):
        reply = subprocess.run([cli, "analysis", *map(str, args)], check=True,
                               env=dict(os.environ, DEKZER_PROFILE_DIR=str(output)),
                               capture_output=True, text=True, timeout=30)
        return [json.loads(line) for line in reply.stdout.splitlines()]
    # Each problem starts as a real registered Track whose test medium goes offline.
    detached = output / "Detached"
    detached.mkdir()
    offline = []
    for track, title in tracks[25:]:
        source = music / (title + ".wav")
        source.rename(detached / source.name)
        request = command("submit", f"offline-{track}", "preview", "track", track)[0]["id"]
        command("run", request)
        offline.append((request, track, title))
    command("workload", "pause")
    for track, _ in tracks[:25]:
        request = command("submit", f"pending-{track}", "preview", "track", track)[0]["id"]
        command("pause", request)
    # Pending requests sort oldest first, problems newest first.
    return (request, *tracks[24]), offline[0]


def journey(exe, output):
    config = profile(None, 1000)
    config["layout"]["center"] = tabs(panel("analysis", 1))
    app = launch(exe, output, config)
    try:
        wait_for(app, "Analyze Library", timeout=60, role="Button")
        settings = output / "analysis-settings.json"
        def saved_limit():
            return json.loads(settings.read_text()).get("limits", {}).get("storage_bytes") if settings.exists() else None
        click(app, "Analysis options", role="Button")
        click(app, "5 GB", role="MenuItem")
        until(lambda: saved_limit() == 5 << 30, message="the saved analysis limit")
        click(app, "Dekzer menu")
        click(app, "Undo Change Analysis Storage Limit")
        until(lambda: saved_limit() is None, message="the unlimited setting")
        click(app, "Dekzer menu")
        click(app, "Redo Change Analysis Storage Limit")
        until(lambda: saved_limit() == 5 << 30, message="the restored limit")

    finally:
        close(app)

    (pending_id, _, pending_title), (problem_id, track, problem_title) = real_requests(exe, output)
    analysis = output / "dekzer-analysis.sqlite3"
    app = launch(exe, output)
    report = {"storage_limit_undo_redo": True}
    try:
        hwnd, _ = wait_for(app, "In progress · 25", timeout=60)
        report["dpi"] = ctypes.windll.user32.GetDpiForWindow(hwnd)
        control_rects(hwnd, ["Next page of work in progress"], focus=True)
        press(hwnd, 0x0D)
        def label(prefix):
            return next((c["name"] for c in named_controls(hwnd)
                         if c["kind"] == "Button" and c["name"].startswith(prefix)
                         and "Waveform preview" in c["name"]), None)
        pending = pending_title + " · Waveform preview"
        wait_for(app, f"Show {pending}", role="Button")
        wait_for(app, "Needs attention · 25")
        control_rects(hwnd, ["Next page of work needing attention"], focus=True)
        press(hwnd, 0x20)
        problem = problem_title + " · Waveform preview"
        wait_for(app, f"Show problems in {problem}", role="Button")
        click(app, f"Show problems in {problem}", role="Button")
        wait_for(app, f"Retry {problem}", role="Button")
        click(app, "Show all analysis", role="Button")
        wait_for(app, f"Show problems in {problem}", role="Button")
        screenshot(hwnd, output / "later-pages.png")
        report.update(paused=25, unresolved=25, last_problem=problem, paging_keys=["Enter", "Space"])

        # Hold the resolver so the promoted request can move to page one while
        # its detail stays open on page two.
        wait_for(app, "Resume All Analysis", role="Button")
        click(app, f"Show {pending}", role="Button")
        click(app, f"Resume {pending}", role="Button")
        click(app, f"Analyze {pending} Next", role="Button")
        wait_for(app, f"Pause {pending}", role="Button")

        def prioritized():
            with sqlite3.connect(analysis.as_uri() + "?mode=ro", uri=True) as db:
                return db.execute("SELECT id,token FROM requests WHERE id="
                                  "(SELECT next_request FROM execution_policy)").fetchone()

        promoted, token = until(prioritized, message="the inspected workload moved to first place")
        assert promoted == pending_id, (promoted, pending_id)
        with sqlite3.connect(analysis.as_uri() + "?mode=ro", uri=True) as db:
            title, = db.execute("SELECT l.label FROM request_labels l JOIN requests r ON r.id=l.request "
                                "WHERE r.token=?", [token]).fetchone()
        assert pending == title + " · Waveform preview", (pending, title)
        screenshot(hwnd, output / "promoted-detail.png")
        click(app, f"Stop analyzing {pending}", role="Button")
        wait_for(app, "This work is finished.")
        click(app, "Show all analysis", role="Button")
        click(app, "Resume All Analysis", role="Button")
        # Twenty-four workloads fit one page, so the group loses its heading.
        until(lambda: label("Show "), message="the first page of paused requests")
        until(lambda: all(not c["name"].startswith("In progress")
                          for c in named_controls(hwnd)), message="one page of work")
        with sqlite3.connect(analysis.as_uri() + "?mode=ro", uri=True) as db:
            assert db.execute("SELECT count(*) FROM requests WHERE control='paused'").fetchone() == (24,)
            assert db.execute("SELECT control FROM requests WHERE id=?", [pending_id]).fetchone() == ("canceled",)
        # Restore the original verified bytes and retry the failed Track from Activity.
        title = problem.removesuffix(" · Waveform preview")
        source = output / "Music" / (title + ".wav")
        (output / "Detached" / source.name).rename(source)
        # A previous scan legitimately marked the detached file absent. Reconcile
        # the collection through the indexer before retrying analysis admission.
        register_fixture(exe, output, source.parent)
        # The summary can extend below the viewport after the scanner refresh.
        # Activate its keyboard-accessible detail, then retry from that request.
        control_rects(hwnd, [f"Show problems in {problem}"], focus=True)
        press(hwnd, 0x0D)
        wait_for(app, "Show all analysis", role="Button")
        control_rects(hwnd, [f"Retry {problem}"], focus=True)
        press(hwnd, 0x0D)
        def recovered():
            with sqlite3.connect(analysis.as_uri() + "?mode=ro", uri=True) as db:
                return db.execute("SELECT a.id FROM members m JOIN jobs j ON j.id=m.job "
                                  "JOIN artifacts a ON a.job=j.id AND a.product=1 "
                                  "WHERE m.request=? AND m.track=? AND j.state='ready'", [problem_id, track]).fetchone()
        until(recovered, timeout=60, message="the retried Track completed after reconnect")
        verify_products(exe, output, problem_id, "preview", ("track", track), [track])
        report.update(promoted_off_page=token, settled=True, reconnected=title)
    finally:
        close(app)
    (output / "result.json").write_text(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        verify_worker()
        args.output.mkdir(parents=True, exist_ok=False)
        try:
            journey(args.exe, args.output)
        except Exception:
            (args.output / "failure.log").write_text(traceback.format_exc())
            raise
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 360)
