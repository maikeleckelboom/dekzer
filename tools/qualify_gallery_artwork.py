"""Verify live release and player artwork edits on a private Windows desktop."""
import argparse
import hashlib
import json
from pathlib import Path
import ctypes as C
from ctypes import wintypes as W
import subprocess
import sys
import traceback

from PIL import Image
from capture_interface import control_rects
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import named_controls, resize
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import click, close, launch, wait_for
from qualify_release_page import artwork_pixels
from qualify_spectrum import print_window
from qualify_music_browser import right_click
from qualify_workspace_dock import drag, center


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    member = str(albums["Live Set (CD1)"])
    database = profile / "dekzer-library.sqlite3"
    current, prefs, _ = scenarios(root, albums, profile / "Presentation Library")["release-cue"]
    app = launch(exe, profile, settings(current, prefs))
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1240, 670)
        add, = control_rects(hwnd, ["Add to Playlist"])
        click(app, "Play", min_y=add[1])
        click(app, "Pause")
        wait_for(app, "Live Set · Paused")
        controls = ["Artwork of Live Set", "Show playing artwork in panel"]
        rects = control_rects(hwnd, controls)
        baseline = [artwork_pixels(hwnd, rect) for rect in rects]
        def gallery_report():
            result = subprocess.run([exe.with_name("dekzer-cli.exe"), "artwork-gallery", database, member, "release"],
                                    text=True, capture_output=True)
            if result.returncode:
                # The read spans discovery and a binding check. An in-flight
                # native edit can invalidate that snapshot before it returns.
                if any(reason in result.stderr for reason in
                       ("collection scan is required", "Gallery binding changed")):
                    return None
                raise RuntimeError(f"Reading the release gallery failed: {result.stderr.strip()}")
            return json.loads(result.stdout)

        gallery = until(gallery_report, timeout=60, message="completed startup collection scan")
        occurrence = Path("release-proof.png")
        file = Path(gallery["folder"]) / occurrence
        assert profile.resolve() in file.resolve().parents and not file.exists()
        color = (0, 221, 80)
        Image.new("RGB", (192, 192), color).save(file)
        digest = hashlib.sha256(file.read_bytes()).hexdigest()

        def commit(change):
            report = until(gallery_report, message="live gallery owner")
            request = json.dumps(dict(binding=report["binding"], change=change))
            subprocess.run([exe.with_name("dekzer-cli.exe"), "artwork-edit", database, member, request], check=True)

        def color_fraction(rect):
            pixels = artwork_pixels(hwnd, rect)
            samples = zip(pixels[::3], pixels[1::3], pixels[2::3])
            return sum(all(abs(a - b) < 12 for a, b in zip(pixel, color))
                       for pixel in samples) / (len(pixels) // 3)

        commit(dict(operation="select", path=str(occurrence), digest=digest))
        fractions = until(lambda: (result := [color_fraction(r) for r in rects])
                          and min(result) > 0.75 and result,
                          message="committed primary on the release page and paused player")
        commit(dict(operation="clear_primary"))
        until(lambda: all(artwork_pixels(hwnd, r) == before for r, before in zip(rects, baseline)),
              message="original automatic covers after clearing the selection")
        wait_for(app, "Live Set · Paused")
        # Two tiny scans exercise ordering, late menu activation and native-size rendering.
        first = file.with_name("booklet page 1.png")
        second = file.with_name("booklet page 2.png")
        Image.new("RGB", (96, 64), (125, 35, 210)).save(first)
        marker = (19, 186, 233)
        Image.new("RGB", (96, 64), marker).save(second)
        click(app, controls[0])
        page = "Booklet, Booklet page 2"
        click(app, page)
        wait_for(app, "Fit")
        click(app, "Fit")
        wait_for(app, "100%")

        frame = W.RECT()
        assert C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)) == 0
        top = control_rects(hwnd, ["100%"])[0]
        bottom = control_rects(hwnd, [page])[0][1] - frame.top
        def stage_width():
            pixels = print_window(hwnd).convert("RGB")
            stage = pixels.crop((0, top[1] + top[3] - frame.top, pixels.width, bottom))
            return max((list(stage.crop((0, y, stage.width, y + 1)).getdata()).count(marker)
                        for y in range(0, stage.height, 8)), default=0)

        try:
            until(lambda: stage_width() == 96, message="96 source pixels at native device size")
        except RuntimeError:
            print_window(hwnd).save(output / "actual-size.png")
            raise AssertionError(f"Native marker width was {stage_width()} pixels")
        click(app, "Artwork menu")
        click(app, "Arrange Booklet")
        click(app, "Move Booklet page 2 earlier")
        click(app, "Cancel")
        unchanged = gallery_report()
        assert [unchanged["assets"][i]["path"] for i in unchanged["booklet"]] == [first.name, second.name]
        click(app, "Artwork menu")
        click(app, "Arrange Booklet")
        rows = control_rects(hwnd, ["1 of 2, Booklet page 1", "2 of 2, Booklet page 2"])
        drag(hwnd, ("", *rows[1]), center(("", *rows[0])))
        wait_for(app, "1 of 2, Booklet page 2")
        print_window(hwnd).save(output / "arranged.png")
        click(app, "Save")
        def ordered_paths():
            report = gallery_report()
            return [report["assets"][i]["path"] for i in report["booklet"]] if report else []
        until(lambda: ordered_paths()[:2] == [second.name, first.name], message="saved booklet order")
        click(app, "Dekzer menu")
        click(app, "Undo Arrange Booklet")
        until(lambda: ordered_paths()[:2] == [first.name, second.name], message="original booklet order")
        click(app, "Dekzer menu")
        click(app, "Redo Arrange Booklet")
        until(lambda: ordered_paths()[:2] == [second.name, first.name], message="restored booklet order")

        # Keep a Set as Cover menu open while another writer changes the gallery.
        _, point = wait_for(app, page)
        right_click(hwnd, point)
        wait_for(app, "Set as Cover")
        commit(dict(operation="set_role", path=first.name, digest=hashlib.sha256(first.read_bytes()).hexdigest(),
                    role="inlay"))
        until(lambda: "Booklet, Booklet page 1" not in {c["name"] for c in named_controls(hwnd)},
              message="reader installed the changed gallery")
        revision = gallery_report()["binding"]["edit"]
        click(app, "Set as Cover")
        # The rejection notice covers the artwork menu until dismissed.
        notice = "The artwork changed. Open the menu again."
        wait_for(app, notice)
        until(lambda: notice not in {c["name"] for c in named_controls(hwnd)},
              message="artwork menu uncovered after the conflict")
        click(app, "Artwork menu")
        click(app, "Arrange Booklet")
        click(app, "Printed Order")
        click(app, "Save")
        until(lambda: not any((a.get("edit") or {}).get("booklet_order") is not None
                              for a in gallery_report()["assets"]), message="cleared manual order")

        # A successful edit from the fresh menu fences the stale edit at the store.
        final = gallery_report()
        assert final["binding"]["edit"] == revision + 1
        assert not any((a.get("edit") or {}).get("primary") for a in final["assets"])
        (output / "result.json").write_text(json.dumps(dict(dpi=dpi, controls=controls,
            selected_pixel_fractions=fractions, restored=True, paused=True,
            actual_size_device_width=96, stale_menu_rejected=True, booklet_order_restored=True,
            booklet_undo_redo=True), indent=2))
    finally:
        close(app)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            journey(args.exe, args.test_exe, args.output)
        except BaseException:
            (args.output / "failure.log").write_text(traceback.format_exc())
            raise
    else:
        args.output.mkdir(parents=True, exist_ok=False)
        run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe),
             str(args.test_exe), str(args.output), "--worker"], 180)
