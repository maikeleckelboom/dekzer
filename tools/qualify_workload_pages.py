"""Exercise Analysis paging and off-page request controls on a private Windows desktop."""
import argparse
import ctypes
import json
from pathlib import Path
import sqlite3
import sys
import traceback

from capture_interface import control_rects, press
from private_desktop import run, verify_worker
from qualify_identities import until
from capture_reference_workspaces import named_controls
from qualify_music_browser import click, close, launch, panel, profile, tabs, wait_for


def app_window(app):
    return wait_for(app)
from qualify_spectrum import screenshot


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

    with sqlite3.connect(output / "dekzer-library.sqlite3") as db:
        catalog, = db.execute("SELECT instance FROM catalog_identity WHERE id=1").fetchone()
    analysis = output / "dekzer-analysis.sqlite3"
    # Seed only the stopped disposable profile. The player rebuilds the observation
    # indexes from these requests on open. All subsequent changes go through its UI.
    with sqlite3.connect(analysis) as db:
        for n in range(1, 26):
            for group, control, error in [("Pending", "paused", None),
                                          ("Problem", "active", "Playlist is unavailable")]:
                name = f"{group} {n}"
                request = db.execute(
                    "INSERT INTO requests(token,catalog,product,scope,sealed,control,resolution_error) "
                    "VALUES(?,?,1,?,0,?,?)",
                    (name, catalog, json.dumps({"playlist": n}), control, error),
                ).lastrowid
                db.execute("INSERT INTO request_labels VALUES(?,?)", (request, name))

    app = launch(exe, output)
    report = {"storage_limit_undo_redo": True}
    try:
        hwnd, _ = wait_for(app, "In progress · 25", timeout=60)
        report["dpi"] = ctypes.windll.user32.GetDpiForWindow(hwnd)
        control_rects(hwnd, ["Next page of work in progress"], focus=True)
        press(hwnd, 0x0D)
        wait_for(app, "Show Pending 25 · Waveform preview", role="Button")
        wait_for(app, "Needs attention · 25")
        control_rects(hwnd, ["Next page of work needing attention"], focus=True)
        press(hwnd, 0x20)
        problem = "Problem 1 · Waveform preview"
        click(app, f"Show problems in {problem}", role="Button")
        wait_for(app, f"Retry {problem}", role="Button")
        click(app, "Show all analysis", role="Button")
        wait_for(app, f"Show problems in {problem}", role="Button")
        screenshot(hwnd, output / "later-pages.png")
        report.update(paused=25, unresolved=25, last_problem=problem, paging_keys=["Enter", "Space"])

        # Hold the resolver so the promoted request can move to page one while
        # its detail stays open on page two.
        click(app, "Pause All Analysis", role="Button")
        pending = "Pending 25 · Waveform preview"
        click(app, f"Show {pending}", role="Button")
        click(app, f"Resume {pending}", role="Button")
        click(app, f"Analyze {pending} Next", role="Button")
        wait_for(app, f"Pause {pending}", role="Button")

        def prioritized():
            with sqlite3.connect(analysis) as db:
                return db.execute("SELECT token FROM requests WHERE id="
                                  "(SELECT next_request FROM execution_policy)").fetchone() == ("Pending 25",)

        until(prioritized, message="the inspected workload moved to first place")
        screenshot(hwnd, output / "promoted-detail.png")
        click(app, f"Stop analyzing {pending}", role="Button")
        wait_for(app, "This work is finished.")
        click(app, "Show all analysis", role="Button")
        click(app, "Resume All Analysis", role="Button")
        # Twenty-four workloads fit one page, so the group loses its heading.
        wait_for(app, "Show Pending 1 · Waveform preview", role="Button")
        until(lambda: all(not c["name"].startswith("In progress")
                          for c in named_controls(app_window(app))), message="one page of work")
        report.update(promoted_off_page="Pending 25", settled=True)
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
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 180)
