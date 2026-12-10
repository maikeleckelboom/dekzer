"""Browse individual scans across releases, read a page and return through
the Music Browser history on a private Windows desktop."""
import argparse
import io
import struct
import json
from pathlib import Path
import sys
import traceback

from PIL import Image

from capture_design_slices import window_origin
from capture_interface import press
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import named_controls, resize
from private_desktop import run, verify_worker
from qualify_artwork_carousel import write_scans
from qualify_identities import until
from qualify_music_browser import click, close, launch, wait_for
from qualify_playback_indicator import set_filter
from qualify_spectrum import print_window


def page_color(number):
    return tuple(40 + number * step % 180 for step in (17, 47, 71))


def embedded_release(library):
    folder = library / "Scan Archive"
    folder.mkdir(parents=True)
    pixels = Image.new("RGB", (240, 160), (95, 155, 195))
    pixels.save(folder / "cover.jpg")
    encoded = io.BytesIO()
    pixels.save(encoded, format="PNG")
    image = encoded.getvalue()
    for number in range(1, 97):
        Image.new("RGB", (240, 160), page_color(number)).save(folder / f"booklet page {number}.png")
    # A native FLAC back-cover block, deliberately omitting declared geometry.
    picture = struct.pack(">II", 4, 9) + b"image/png" + struct.pack(">6I", 0, 0, 0, 24, 0, len(image)) + image
    fixture = Path(__file__).resolve().parents[1] / "crates/media_core/tests/fixtures/impulses.flac"
    audio = bytearray(fixture.read_bytes())
    at = 4
    while True:
        last = audio[at] & 128
        audio[at] &= 127
        at += 4 + int.from_bytes(audio[at + 1:at + 4], "big")
        if last:
            break
    (folder / "Archive.flac").write_bytes(audio[:at] + bytes([134]) + len(picture).to_bytes(3, "big") + picture + audio[at:])
    (folder / "Archive.cue").write_text('TITLE "Scan Archive"\nFILE "Archive.flac" WAVE\n'
                                        '  TRACK 01 AUDIO\n    TITLE "Archive"\n    INDEX 01 00:00:00\n')


def dense_pages(hwnd):
    # Every sampled center belongs to a different file. Exclude the last
    # partially clipped row above the transport, using native screen pixels.
    controls = named_controls(hwnd)
    play = next(c for c in controls if c["name"] in ("Play", "Pause") and c["kind"] == "Button")
    left, top = window_origin(hwnd)
    points = []
    for c in controls:
        if c["kind"] != "Button" or not c["name"].startswith("Scan Archive · Booklet page "):
            continue
        x, y = c["x"] + c["width"] // 2, c["y"] + c["height"] // 3
        if y < play["y"] - play["height"]:
            points.append(((x - left, y - top), page_color(int(c["name"].split()[-1]))))
    if len(points) < 30:
        return None
    image = print_window(hwnd)
    if all(image.getpixel(point) == color for point, color in points):
        return len(points)
    return None


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile, prepare_library=embedded_release)
    library = profile / "Presentation Library"
    write_scans(library / "Live Set")
    current, prefs, _ = scenarios(root, albums, library)["tracks"]
    app = launch(exe, profile, settings(current, prefs))
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1320, 780)
        click(app, "Artwork")
        wait_for(app, "All collections")
        wait_for(app, "Live Set · Front cover", timeout=40)
        # Wait for the colored scan itself. Accessible names precede texture delivery.
        until(lambda: (30, 200, 220) in print_window(hwnd).convert("RGB").resize((330, 195)).getdata(),
              timeout=30, message="cross-release scan thumbnails")
        print_window(hwnd).save(output / "overview.png")
        click(app, "Filter this view", role="Button")
        set_filter(app, "Live Set")
        click(app, "Browse artwork of Live Set", timeout=40)
        wait_for(app, "Live Set · Booklet page 2", timeout=40)
        click(app, "Booklet")
        wait_for(app, "Live Set · Booklet page 3")
        assert "Live Set · Front cover" not in {c["name"] for c in named_controls(hwnd)}
        print_window(hwnd).save(output / "booklet.png")
        click(app, "Live Set · Booklet page 2")
        wait_for(app, "Booklet page 2, 3 of 4")
        click(app, "Close Artwork")
        wait_for(app, "Live Set · Booklet page 3")
        assert "Live Set · Front cover" not in {c["name"] for c in named_controls(hwnd)}
        resize(hwnd, 800, 640)
        print_window(hwnd).save(output / "narrow.png")
        click(app, "Live Set · Booklet page 1")
        click(app, "Artwork menu")
        click(app, "Show in Artwork Panel")
        wait_for(app, "Pinned, follow playback")
        # Use the docked reader's own menu; the tab's button is at the right.
        _, pin = wait_for(app, "Pinned, follow playback")
        click(app, "Artwork menu", min_x=pin.x)
        click(app, "Go to Release")
        wait_for(app, "Artwork of Live Set")
        print_window(hwnd).save(output / "music-narrow.png")
        resize(hwnd, 1320, 780)
        click(app, "Artwork", role="TabItem")
        _, pin = wait_for(app, "Pinned, follow playback")
        click(app, "Artwork menu", min_x=pin.x)
        click(app, "Artwork Library")
        wait_for(app, "All collections")
        click(app, "Filter this view", role="Button")
        set_filter(app, "Scan Archive")
        click(app, "Browse artwork of Scan Archive")
        wait_for(app, "Scan Archive · Booklet page 1")
        visible = sum(c["name"].startswith("Scan Archive · Booklet page ") for c in named_controls(hwnd))
        assert 0 < visible < 96, f"unbounded artwork grid: {visible} pages"
        resize(hwnd, 1940, 1120)
        dense = until(lambda: dense_pages(hwnd), timeout=30, message="every visible booklet scan at wide size")
        resize(hwnd, 1320, 780)
        if not any(c["name"] == "Filter this view" and c["kind"] == "Edit" for c in named_controls(hwnd)):
            click(app, "Filter this view", role="Button")
        set_filter(app, "page 96")
        click(app, "Scan Archive · Booklet page 96")
        wait_for(app, "Booklet page 96, 97 of 97")
        click(app, "Close Artwork")
        wait_for(app, "Scan Archive · Booklet page 96")
        set_filter(app, "")
        press(hwnd, 0x08)
        click(app, "Embedded Artwork")
        click(app, "Archive.flac")
        click(app, "Disc 1", role="Button")
        def embedded_tile():
            return next((c["name"] for c in named_controls(hwnd)
                         if c["name"].startswith("Scan Archive · ") and "back cover" in c["name"].lower()), None)
        until(embedded_tile, timeout=30, message="selected FLAC back cover")
        click(app, embedded_tile())
        wait_for(app, "Close Artwork")
        click(app, "Close Artwork")
        until(embedded_tile, timeout=30, message="return to the selected FLAC source")
        result = dict(dpi=dpi, scoped_booklet=True, history=True, panel_to_music=True, embedded=True,
                      panel_to_library=True, visible_of_96_pages=visible, dense_page_colors=dense)
        (output / "result.json").write_text(json.dumps(result, indent=2))
    except BaseException:
        if app.poll() is None and (hwnd := wait_for(app)):
            print_window(hwnd).save(output / "failure.png")
            (output / "controls.json").write_text(json.dumps(named_controls(hwnd), indent=2))
        raise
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
             str(args.test_exe), str(args.output), "--worker"], 300)
