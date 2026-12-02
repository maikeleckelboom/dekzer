"""Verify live release and player artwork edits on a private Windows desktop."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import traceback

from PIL import Image
from capture_interface import control_rects
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import resize
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import click, close, launch, wait_for
from qualify_release_page import artwork_pixels


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    member = str(albums["Live Set (CD1)"])
    database = profile / "library.sqlite3"
    current, prefs, _ = scenarios(root, albums, profile / "Presentation Library")["release-cue"]
    app = launch(exe, profile, settings(current, prefs))
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1240, 670)
        add, = control_rects(hwnd, ["Add to Playlist"])
        click(app, "Play", min_y=add[1])
        click(app, "Pause")
        wait_for(app, "Live Set · Paused")
        controls = ["Artwork of Live Set", "Go to Playing Track"]
        rects = control_rects(hwnd, controls)
        baseline = [artwork_pixels(hwnd, rect) for rect in rects]
        def gallery_report():
            result = subprocess.run([exe, "--artwork-gallery", database, member, "release"],
                                    text=True, capture_output=True)
            if result.returncode and "collection scan is required" in result.stderr:
                return None
            result.check_returncode()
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
            subprocess.run([exe, "--artwork-edit", database, member, request], check=True)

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
        (output / "result.json").write_text(json.dumps(dict(dpi=dpi, controls=controls,
            selected_pixel_fractions=fractions, restored=True, paused=True), indent=2))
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
