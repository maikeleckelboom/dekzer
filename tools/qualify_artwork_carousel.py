"""Qualify the artwork reader's stable geometry and spatial carousel on a
private Windows desktop.

The release's cover is replaced by a large scan of orange stripes before the
player starts, so its pixels arrive in stages: nothing, a thumbnail, then a
preview. Frames sampled while the reader opens must show the cover in one
rectangle from its first appearance to its detailed pixels. The journey then
exercises neighbors, clicks, keys, a drag, the wheel, a double-click, the
full-window view and the reader's saved choices.
"""
import argparse
import ctypes as C
from ctypes import wintypes as W
from collections import deque
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import traceback

from PIL import Image, ImageChops, ImageDraw, ImageStat
from capture_interface import control_rects, held_modifier, press
from capture_music_presentation import scenarios, seed, settings
from capture_reference_workspaces import mouse, named_controls, resize
from private_desktop import run, verify_worker
from qualify_identities import until
from qualify_music_browser import click, close, launch, wait_for
from qualify_spectrum import click_control, kernel, print_window, sample as process_sample
from qualify_waveform import counter_frequency, performance_counter
from qualify_waveform_motion import intervals_ms, quantiles, records
from ui_automation import MissingControl

user32 = C.windll.user32
ORANGE = (236, 112, 18)
STRIPE = (252, 214, 46)
PAGES = [("booklet page 1.png", (1200, 1600), (200, 40, 200)),
         ("booklet page 2.png", (2400, 1200), (30, 200, 220)),
         ("booklet page 3.png", (900, 900), (40, 200, 60))]
VK_LEFT, VK_RIGHT, VK_DOWN, VK_HOME, VK_ESCAPE, VK_0 = 0x25, 0x27, 0x28, 0x24, 0x1B, 0x30


def write_scans(folder):
    """A large striped cover and three solid pages of distinct shapes."""
    cover = Image.new("RGB", (5400, 3600), ORANGE)
    draw = ImageDraw.Draw(cover)
    for x in range(0, 5400, 16):
        draw.rectangle((x, 0, x + 7, 3599), fill=STRIPE)
    cover.save(folder / "cover.jpg", quality=92)
    for name, size, color in PAGES:
        Image.new("RGB", size, color).save(folder / name)


def frame_bounds(hwnd):
    frame = W.RECT()
    assert C.windll.dwmapi.DwmGetWindowAttribute(hwnd, 9, C.byref(frame), C.sizeof(frame)) == 0
    return frame


def orange_mask(image):
    r, g, b = image.split()
    mask = ImageChops.multiply(r.point(lambda v: 255 if v > 190 else 0),
                               b.point(lambda v: 255 if v < 110 else 0))
    return ImageChops.multiply(mask, g.point(lambda v: 255 if 80 < v < 240 else 0))


def orange_hue(image):
    """Orange at any opacity over the dark stage: red above green above
    blue, well apart."""
    r, g, b = image.split()
    red = ImageChops.subtract(r, b).point(lambda v: 255 if v > 60 else 0)
    green = ImageChops.subtract(g, b).point(lambda v: 255 if v > 20 else 0)
    order = ImageChops.subtract(r, g).point(lambda v: 255 if v > 15 else 0)
    return ImageChops.multiply(ImageChops.multiply(red, green), order)


def magenta_mask(image):
    """Magenta at any opacity over the dark stage: red and blue alike, both
    well above green."""
    r, g, b = image.split()
    above = ImageChops.multiply(ImageChops.subtract(r, g).point(lambda v: 255 if v > 40 else 0),
                                ImageChops.subtract(b, g).point(lambda v: 255 if v > 40 else 0))
    alike = ImageChops.difference(r, b).point(lambda v: 255 if v < 30 else 0)
    return ImageChops.multiply(above, alike)


def detail_names(hwnd):
    return [c["name"] for c in named_controls(hwnd) if " of 4" in c["name"]]


def position(hwnd):
    names = detail_names(hwnd)
    return next((int(n.split(" of 4")[0].split()[-1]) for n in names), None)


def expect_position(hwnd, n, message):
    until(lambda: position(hwnd) == n, timeout=6, message=message)


def screen(hwnd, x, y):
    """A screen point from image coordinates of a print_window sample."""
    frame = frame_bounds(hwnd)
    return W.POINT(frame.left + round(x), frame.top + round(y))


def sample(hwnd, start):
    """A PrintWindow sample: the time since `start`, an orange mask and the
    green channel."""
    image = print_window(hwnd).convert("RGB")
    return time.monotonic() - start, orange_mask(image), image.getchannel("G")


def full_window_points(hwnd):
    controls = named_controls(hwnd)
    stage = next(c for c in controls if c["name"] == "Artwork, full window")
    images = [c for c in controls if c["kind"] == "Image"]
    current = next(c for c in images if " of " in c["name"])
    center = W.POINT(current["x"] + current["width"] // 2, current["y"] + current["height"] // 2)
    for y in (0.08, 0.18, 0.35, 0.55, 0.75):
        for x in (0.3, 0.15, 0.55, 0.7, 0.08, 0.88):
            point = W.POINT(stage["x"] + round(x * stage["width"]), stage["y"] + round(y * stage["height"]))
            if all(not (c["x"] - 3 <= point.x <= c["x"] + c["width"] + 3 and
                        c["y"] - 3 <= point.y <= c["y"] + c["height"] + 3) for c in images):
                return center, point
    raise AssertionError("The full-window stage has no exposed backdrop")


def sample_wrap(app, hwnd, output):
    # Capture the spatial handoff independently of the separate input
    # period used for frame timing. Strip out player and workspace activity.
    frame = frame_bounds(hwnd)
    menu, close_button = control_rects(hwnd, ["Artwork menu", "Close Artwork"])
    art = next(c for c in named_controls(hwnd) if c["name"] == "Artwork" and c["kind"] == "Group")
    crop = (art["x"] - frame.left, menu[1] + menu[3] - frame.top + 2,
            close_button[0] + close_button[2] - frame.left,
            art["y"] + art["height"] - frame.top - 2)
    history = deque(maxlen=32)
    frames = []
    times = []
    def capture():
        image = print_window(hwnd).convert("RGB").crop(crop)
        image.thumbnail((520, 360))
        return image
    def middle(image):
        return image.getpixel((image.width // 2, image.height // 2))
    def green_center():
        r, g, b = middle(capture())
        return g > r + 60 and g > b + 60
    until(green_center, timeout=4, message="the last green page fills the stage")
    click(app, "Start Slideshow")
    deadline = time.monotonic() + 16
    crossed = None
    while time.monotonic() < deadline:
        now = time.monotonic()
        sample = capture()
        if crossed is None:
            history.append((now, sample))
            r, g, b = middle(sample)
            if r > b + 60 and g > b + 20 and r > g:
                crossed = now
                times, frames = map(list, zip(*history))
        else:
            times.append(now)
            frames.append(sample)
            if now - crossed >= 0.8:
                break
        time.sleep(0.035)
    assert crossed is not None, "the vertical slideshow did not bring the cover into focus"
    durations = [round(1000 * (b - a)) for a, b in zip(times, times[1:])] + [450]
    frames[0].save(output / "slideshow.webp", save_all=True, append_images=frames[1:],
                   duration=durations, loop=0, lossless=True)


def timed_navigation(app, hwnd, navigate=True):
    kernel.OpenThread.restype = W.HANDLE
    thread = kernel.OpenThread(0x0800, False, user32.GetWindowThreadProcessId(hwnd, None))
    if not thread:
        raise C.WinError()
    try:
        before = process_sample(app, thread)
        start = performance_counter()
        for key in (0x21, 0x22) * 8:
            if navigate:
                press(hwnd, key)
            time.sleep(0.16)
        end = performance_counter()
        after = process_sample(app, thread)
    finally:
        kernel.CloseHandle(W.HANDLE(thread))
    seconds = after[0] - before[0]
    return dict(start=start, end=end, seconds=seconds,
                process_cpu_cores=(after[1] - before[1]) / seconds,
                ui_cpu_cores=(after[2] - before[2]) / seconds,
                private_mib=[before[3], after[3]])


def journey(exe, test_exe, output):
    verify_worker()
    profile = output / "profile"
    root, albums = seed(test_exe, profile)
    library = profile / "Presentation Library"
    write_scans(library / "Live Set")
    current, prefs, _ = scenarios(root, albums, library)["release-cue"]
    stages = output / "stages.csv"
    os.environ["DEKZER_PRESENTATION_STAGES"] = str(stages)
    app = launch(exe, profile, settings(current, prefs))
    result = {}
    try:
        hwnd = wait_for(app)
        dpi = resize(hwnd, 1320, 760)
        scale = dpi / 96
        result["dpi"] = dpi
        frame = frame_bounds(hwnd)
        member = str(albums["Live Set (CD1)"])

        def scanned():
            report = subprocess.run([exe.with_name("dekzer-cli.exe"), "artwork-gallery", profile / "dekzer-library.sqlite3",
                                     member, "release"], text=True, capture_output=True)
            return report.returncode == 0

        until(scanned, timeout=60, message="completed startup collection scan")
        add, = control_rects(hwnd, ["Add to Playlist"])
        click(app, "Play", min_y=add[1])
        click(app, "Pause")
        wait_for(app, "Live Set · Paused")
        # 1. Progressive delivery keeps one rectangle. Every frame is sampled
        # while the reader opens, then a few a second until the cover shows
        # its stripes: a 19-megapixel scan takes seconds to decode in an
        # unoptimized build.
        _, point = wait_for(app, "Artwork of Live Set")
        page = print_window(hwnd).convert("RGB")
        click_control(hwnd, point)
        start = time.monotonic()
        samples = []
        while time.monotonic() - start < 2.5:
            samples.append(sample(hwnd, start))
        wait_for(app, "Full Window")
        strip = control_rects(hwnd, ["Booklet, Booklet page 1"])[0]
        menu = control_rects(hwnd, ["Artwork menu"])[0]
        close_button = control_rects(hwnd, ["Close Artwork"])[0]
        stage_top = menu[1] + menu[3] - frame.top + round(2 * scale)
        stage_bottom = strip[1] - frame.top - round(6 * scale)
        stage_right = close_button[0] + close_button[2] - frame.left
        stage_left = strip[0] - frame.left - round(12 * scale)
        band = (stage_left, stage_top, stage_right, stage_bottom)

        def cover_box(mask):
            box = mask.crop(band).getbbox()
            return box and (box[0] + stage_left, box[1] + stage_top,
                            box[2] + stage_left, box[3] + stage_top)

        def measure(at, mask, green):
            """The cover's rectangle and the contrast at its middle, where
            stripes resolve only in decoded detail, not in a thumbnail."""
            box = cover_box(mask)
            if box is None:
                return at, None, None
            cx, cy = (box[0] + box[2]) // 2, (box[1] + box[3]) // 2
            patch = green.crop((cx - 40, cy - 40, cx + 40, cy + 40))
            return at, box, ImageStat.Stat(patch).stddev[0]

        # Frames drawn before the reader replaced the release page still show
        # the page's own cover.
        page_cover = cover_box(orange_mask(page))
        while samples and page_cover and cover_box(samples[0][1]) == page_cover:
            samples.pop(0)
        measured = [measure(*s) for s in samples]
        while (not measured or (measured[-1][2] or 0) <= 25) and time.monotonic() - start < 30:
            time.sleep(0.1)
            measured.append(measure(*sample(hwnd, start)))
        shown = [box for _, box, _ in measured if box]
        assert shown, "The cover never appeared"
        spread = [max(abs(a[i] - b[i]) for a in shown for b in shown) for i in range(4)]
        first = next(at for at, box, _ in measured if box)
        refined = next((at for at, _, detail in measured if (detail or 0) > 25), None)
        result["opening"] = dict(samples=len(measured), first_cover_s=round(first, 3),
                                 refined_s=refined and round(refined, 3),
                                 cover_frames=len(shown), box=list(shown[-1]),
                                 edge_spread_px=spread,
                                 detail=[(round(a, 3), round(d, 1)) for a, _, d in measured
                                         if d is not None])
        (output / "opening.json").write_text(json.dumps(result["opening"], indent=2))
        if max(spread) > 2:
            for i, (_, mask, _) in enumerate(samples):
                mask.crop(band).save(output / f"opening-{i:03}.png")
            raise AssertionError(f"The cover moved while its pixels arrived: {spread}")
        assert refined, f"The cover never showed its stripes: {measured[-1]}"
        print_window(hwnd).save(output / "opened.png")

        # 2. The next page is partly in view, on the right, and a click goes there.
        image = print_window(hwnd).convert("RGB")
        box = shown[-1]
        magenta = magenta_mask(image.crop((box[2], stage_top, stage_right, stage_bottom))).getbbox()
        assert magenta, "No neighbor beside the cover"
        neighbor = (box[2] + magenta[0], stage_top + magenta[1],
                    box[2] + magenta[2], stage_top + magenta[3])
        visible = neighbor[2] - neighbor[0]
        assert neighbor[2] >= stage_right - round(4 * scale), "The neighbor is not cut by the edge"
        result["neighbor_visible_px"] = visible
        click_control(hwnd, screen(hwnd, (neighbor[0] + neighbor[2]) / 2,
                                   (neighbor[1] + neighbor[3]) / 2))
        expect_position(hwnd, 2, "a click on the neighbor travels to it")

        # 3. Keys follow the horizontal axis.
        press(hwnd, VK_RIGHT)
        expect_position(hwnd, 3, "Right steps forward")
        press(hwnd, VK_LEFT)
        expect_position(hwnd, 2, "Left steps back")
        press(hwnd, VK_HOME)
        expect_position(hwnd, 1, "Home returns to the cover")

        # 4. A drag moves the sequence with the pointer. Held still past
        # halfway and let go, it settles on the next image; a quick flick
        # goes one on. The portrait page is 3:4, so its center is known from
        # its visible height.
        page_center = neighbor[0] + (neighbor[3] - neighbor[1]) * 0.75 / 2
        distance = page_center - (box[0] + box[2]) / 2
        center = ((stage_left + stage_right) / 2, (stage_top + stage_bottom) / 2)

        def drag_by(length, steps, pause, hold):
            start = screen(hwnd, *center)
            path = [screen(hwnd, center[0] - length * i / steps, center[1])
                    for i in range(1, steps + 1)]
            mouse(hwnd, 0x200, start, 0)
            mouse(hwnd, 0x201, start, 1)
            for p in path:
                mouse(hwnd, 0x200, p, 1)
                time.sleep(pause)
            # Capturing a held drag is useful for the geometry assertion.
            # A capture before a flick's release would age its velocity samples.
            mid = None
            if hold:
                time.sleep(hold)
                mid = print_window(hwnd).convert("RGB")
            mouse(hwnd, 0x202, path[-1], 0)
            return mid

        # Selection commits before the spring finishes. Compare the drag
        # against the settled Home geometry used to calculate its distance.
        stable = 0
        def cover_at_home():
            nonlocal stable
            _, bounds, _ = measure(*sample(hwnd, time.monotonic()))
            stable = stable + 1 if bounds and max(abs(a - b) for a, b in zip(bounds, box)) <= 1 else 0
            return stable >= 3
        until(cover_at_home, timeout=5, message="the cover has settled at Home")
        length = round(distance * 0.7)
        mid = drag_by(length, 12, 0.03, 0.25)
        expect_position(hwnd, 2, "a drag held past halfway settles on the next image")
        moved = orange_hue(mid).crop(band).getbbox()
        shift = None
        if moved:
            # Images away from the middle are drawn a little smaller about
            # their centers; the height gives the scale, the right edge the
            # center, since the left one may be cut by the stage.
            depth = (moved[3] - moved[1]) / (box[3] - box[1])
            middle = moved[2] + stage_left - (box[2] - box[0]) * depth / 2
            shift = round((box[0] + box[2]) / 2 - middle)
        result["drag"] = dict(length_px=length, cover_shift_px=shift)
        assert shift is not None and abs(shift - length) <= 3, \
            f"The cover did not follow the pointer: {length} px drag moved it {shift}"
        drag_by(round(distance * 0.12), 4, 0.01, 0)
        expect_position(hwnd, 3, "a quick flick goes one on")

        # 5. A plain notch steps along the sequence. Ctrl+wheel zooms at the pointer.
        notch = screen(hwnd, *center)
        position_word = ((notch.y & 0xffff) << 16) | (notch.x & 0xffff)
        def wheel(delta, control=False):
            user32.SendMessageW(hwnd, 0x20A, ((delta & 0xffff) << 16) | (8 if control else 0), position_word)

        wheel(120)
        expect_position(hwnd, 2, "wheel up returns to the previous image")
        wheel(-120)
        expect_position(hwnd, 3, "wheel down advances in a horizontal sequence")
        wait_for(app, "Fit")
        with held_modifier(hwnd, 0x11):
            wheel(120, control=True)
        until(lambda: any(c["name"].endswith("%") for c in named_controls(hwnd)), timeout=4,
              message="Ctrl+wheel zooms in")
        zoom = next(c["name"] for c in named_controls(hwnd) if c["name"].endswith("%"))
        wheel(-120)
        wait_for(app, zoom)
        expect_position(hwnd, 3, "scrolling a magnified image preserves its page and scale")
        result["ctrl_wheel_zoom_label"] = zoom
        press(hwnd, VK_0)
        wait_for(app, "Fit")

        # 6. A double-click shows actual size, and Escape fits again.
        click_control(hwnd, notch)
        click_control(hwnd, notch)
        wait_for(app, "100%")
        press(hwnd, VK_ESCAPE)
        wait_for(app, "Fit")

        # 7. The full-window view: Escape, a backdrop click and a drag released
        # outside the backdrop.
        click(app, "Full Window")
        wait_for(app, "Exit Full Window")
        print_window(hwnd).save(output / "full-window.png")
        press(hwnd, VK_ESCAPE)
        until(lambda: not control_rects_or_none(hwnd, "Exit Full Window"), timeout=4,
              message="Escape leaves the full-window view")
        click(app, "Full Window")
        wait_for(app, "Exit Full Window")
        origin, backdrop = full_window_points(hwnd)
        mouse(hwnd, 0x200, origin, 0)
        mouse(hwnd, 0x201, origin, 1)
        for i in range(1, 9):
            pt = W.POINT(origin.x + (backdrop.x - origin.x) * i // 8,
                         origin.y + (backdrop.y - origin.y) * i // 8)
            mouse(hwnd, 0x200, pt, 1)
            time.sleep(0.02)
        mouse(hwnd, 0x202, backdrop, 0)
        time.sleep(0.6)
        assert control_rects_or_none(hwnd, "Exit Full Window"), "A drag closed the full window"
        _, backdrop = full_window_points(hwnd)
        click_control(hwnd, backdrop)
        until(lambda: not control_rects_or_none(hwnd, "Exit Full Window"), timeout=4,
              message="a backdrop click leaves the full-window view")

        # 8. Hide the filmstrip and turn the sequence vertical from the menu.
        click(app, "Artwork menu")
        click(app, "Show Filmstrip")
        until(lambda: not control_rects_or_none(hwnd, "Booklet, Booklet page 1"), timeout=4,
              message="the filmstrip hides")
        click(app, "Artwork menu")
        click(app, "Orientation")
        click(app, "Vertical")
        time.sleep(0.4)
        click_control(hwnd, screen(hwnd, *center))
        press(hwnd, VK_HOME)
        expect_position(hwnd, 1, "reset to the cover after the full-window drag")
        press(hwnd, VK_DOWN)
        expect_position(hwnd, 2, "Down steps forward in a vertical sequence")
        wheel(-120)
        expect_position(hwnd, 3, "wheel down advances in a vertical sequence")
        wait_for(app, "Fit")
        print_window(hwnd).save(output / "vertical.png")
        # A burst of fractional Win32 wheel input takes the continuous-scroll path.
        # Move past the end so the expected page is independent of panel height.
        for _ in range(80):
            wheel(-30)
        expect_position(hwnd, 4, "fine downward scrolling settles at the next vertical page")
        wait_for(app, "Fit")
        press(hwnd, VK_HOME)
        expect_position(hwnd, 1, "return to the cover after fine scrolling")
        press(hwnd, VK_DOWN)
        expect_position(hwnd, 2, "step to the second image")
        press(hwnd, VK_DOWN)
        expect_position(hwnd, 3, "restore the page for the motion journey")

        # Keep the audio renderer and transport running while retargeting the
        # warmed carousel. Measure submitted frames independently of UIA.
        click(app, "Play")
        wait_for(app, "Pause")
        click_control(hwnd, screen(hwnd, *center))
        start_page = position(hwnd)
        result["playback_only"] = timed_navigation(app, hwnd, navigate=False)
        result["first_motion"] = timed_navigation(app, hwnd)
        result["motion"] = timed_navigation(app, hwnd)
        expect_position(hwnd, start_page, "rapid retargets preserve the final page")
        wait_for(app, "Pause")
        click(app, "Pause")
        click_control(hwnd, screen(hwnd, *center))
        result["paused_motion"] = timed_navigation(app, hwnd)
        result["paused_idle"] = timed_navigation(app, hwnd, navigate=False)
        press(hwnd, 0x23)
        expect_position(hwnd, 4, "End reaches the final page")
        sample_wrap(app, hwnd, output)
        expect_position(hwnd, 1, "the slideshow wraps to the cover")
        click(app, "Stop Slideshow")
        result["slideshow_wrap"] = True
        time.sleep(1.5)
        idle_start = performance_counter()
        time.sleep(1)
        idle_end = performance_counter()
    except BaseException:
        if app.poll() is None and (hwnd := wait_for(app)):
            print_window(hwnd).save(output / "failure.png")
            (output / "controls.json").write_text(json.dumps(named_controls(hwnd), indent=1))
        raise
    finally:
        close(app)
    saved = json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))
    readers = [state["reader"] for state in find_states(saved) if "reader" in state]
    assert {"orientation": "vertical", "filmstrip": False} in readers, readers
    result["saved_reader"] = readers
    phase = result["motion"]
    frequency = counter_frequency()
    trace = records(stages)
    observed = [r for r in trace if phase["start"] <= r.qpc <= phase["end"]]
    # DXGI reports STATUS_OCCLUDED on a private desktop. Renderer activity
    # and display presentation are separate observations.
    presents = [r for r in observed if r.stage == "present"]
    frames = sorted(r.qpc for r in presents)
    poses = sorted(r.qpc for r in observed if r.stage == "artwork_prepaint")
    phase["present_status"] = {hex(status): sum(r.detail == status for r in presents)
                               for status in sorted({r.detail for r in presents})}
    phase["artwork_interval_ms"] = quantiles(intervals_ms(poses, frequency))
    phase["audio_callbacks"] = sum(r.stage == "audio_callback" for r in observed)
    phase["idle_artwork_frames_per_second"] = sum(r.stage == "artwork_prepaint" and
        idle_start <= r.qpc < idle_end for r in trace) * frequency / (idle_end - idle_start)
    artwork = [r.ticks * 1000 / frequency for r in observed if r.stage == "artwork_prepaint"]
    phase.update(presents=len(frames), present_interval_ms=quantiles(intervals_ms(frames, frequency)),
                 artwork_prepaint_ms=quantiles(artwork))
    assert len(frames) > 2 and artwork and phase["audio_callbacks"], "missing motion or audio samples"
    (output / "result.json").write_text(json.dumps(result, indent=2))
    def growth(phase):
        before, after = phase["private_mib"]
        return after - before
    # The retained-atlas defect consumed 62–65 MiB on each 16-turn burst.
    # Allow background playback growth and half that regression on a warm repeat.
    assert growth(phase) <= max(0, growth(result["playback_only"])) + 32, (
        f"repeated navigation retained {growth(phase):.1f} MiB")


def control_rects_or_none(hwnd, label):
    try:
        return control_rects(hwnd, [label])
    except MissingControl:
        return None


def find_states(value):
    if isinstance(value, dict):
        yield value
        for child in value.values():
            yield from find_states(child)
    elif isinstance(value, list):
        for child in value:
            yield from find_states(child)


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
             str(args.test_exe), str(args.output), "--worker"], 240)
