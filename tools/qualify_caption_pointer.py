"""Check that controls in the window's top row take real mouse input.

The top row is the native caption: free space must answer HTCAPTION so the
window drags, while every control drawn in it must answer HTCLIENT so a click
reaches it. Hit testing alone runs on any desktop. The final check clicks
Settings' Back to Workspace with the physical mouse, so this journey runs on
the visible desktop: it places a disposable, silent player, restores the
pointer and the previously focused window afterwards, and touches nothing
else.

    python tools/qualify_caption_pointer.py <dekzer.exe> <output>
"""
import ctypes as C
import json
import os
import subprocess
import sys
import time
import traceback
from ctypes import wintypes as W
from pathlib import Path

from capture_interface import modified_key
from capture_reference_workspaces import capture, named_controls
from qualify_spectrum import find_window

u = C.windll.user32
u.SetThreadDpiAwarenessContext(C.c_void_p(-4))
u.WindowFromPoint.argtypes = [W.POINT]
u.WindowFromPoint.restype = W.HWND
u.GetForegroundWindow.restype = W.HWND

HTCLIENT, HTCAPTION = 1, 2
NATIVE = {"Minimize": 8, "Maximize": 9, "Restore": 9, "Close": 20}
BACK = "Back to Workspace"


def wait(check, message, timeout=6.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise RuntimeError(message)


def lparam(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def hit(hwnd, x, y):
    """The window's answer to WM_NCHITTEST with the pointer resting at x, y."""
    client = W.POINT(x, y)
    u.ScreenToClient(hwnd, C.byref(client))
    u.SendMessageW(hwnd, 0x200, 0, lparam(client.x, client.y))
    time.sleep(0.03)
    return u.SendMessageW(hwnd, 0x84, 0, lparam(x, y))


def top_row(hwnd, header):
    r = W.RECT()
    u.GetWindowRect(hwnd, C.byref(r))
    return [c for c in named_controls(hwnd, r.top, r.top + header)
            if c["kind"] in {"Button", "TabItem", "ComboBox", "MenuItem", "SplitButton"}]


def audit(hwnd, header):
    """Each control in the top row, and what Windows thinks lies under it."""
    rows = []
    for c in top_row(hwnd, header):
        x, y = c["x"] + c["width"] // 2, c["y"] + c["height"] // 2
        rows.append(dict(name=c["name"], kind=c["kind"], at=[x, y], hit=hit(hwnd, x, y)))
    return rows


def failures(rows):
    return [r for r in rows if r["hit"] != NATIVE.get(r["name"], HTCLIENT)]


def main():
    exe, out = Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve()
    out.mkdir(parents=True)
    result = dict(exe=str(exe))

    def save():
        (out / "results.json").write_text(json.dumps(result, indent=2))

    previous, cursor = u.GetForegroundWindow(), W.POINT()
    u.GetCursorPos(C.byref(cursor))
    hwnd = None
    with (out / "native.log").open("wb") as log:
        app = subprocess.Popen([exe, "--qualify-silent"], stdout=log, stderr=log,
                               env=dict(os.environ, DEKZER_PROFILE_DIR=str(out)))
        try:
            hwnd = wait(lambda: find_window(app.pid), "No player window", 12)
            dpi = u.GetDpiForWindow(hwnd)
            header = round(40 * dpi / 96)
            result["dpi"] = dpi
            u.SetWindowPos(hwnd, W.HWND(-1), 200, 160, round(1280 * dpi / 96), round(800 * dpi / 96), 0x40)
            time.sleep(1.5)

            result["workspace"] = audit(hwnd, header)
            workspace_tabs = {r["name"] for r in result["workspace"] if r["kind"] == "TabItem"}
            if not workspace_tabs:
                raise RuntimeError("The initial workspace has no caption tabs")
            capture(hwnd, out / "workspace.png")

            modified_key(hwnd, 0x11, 0xBC)
            wait(lambda: any(c["name"] == BACK for c in top_row(hwnd, header)), "Settings did not open")
            time.sleep(0.4)
            result["settings"] = audit(hwnd, header)
            capture(hwnd, out / "settings.png")
            back = next(r for r in result["settings"] if r["name"] == BACK)
            rect = W.RECT()
            u.GetWindowRect(hwnd, C.byref(rect))
            result["settings_free_caption"] = hit(hwnd, (rect.left + rect.right) // 2, back["at"][1])

            # The physical click.
            u.SetForegroundWindow(hwnd)
            x, y = back["at"]
            u.SetCursorPos(x, y)
            time.sleep(0.15)
            assert u.WindowFromPoint(W.POINT(x, y)) == hwnd, "The player is not under the pointer"
            u.mouse_event(2, 0, 0, 0, 0)
            time.sleep(0.04)
            u.mouse_event(4, 0, 0, 0, 0)
            result["back_click_returned"] = wait(
                lambda: workspace_tabs <= {r["name"] for r in top_row(hwnd, header) if r["kind"] == "TabItem"},
                "The pointer click did not restore the workspace tabs")
            capture(hwnd, out / "after-back.png")

            result["failures"] = failures(result["workspace"]) + failures(result["settings"])
            result["passed"] = (result["back_click_returned"] and result["settings_free_caption"] == HTCAPTION
                                and not result["failures"])
        except BaseException:
            result["error"] = traceback.format_exc()
            raise
        finally:
            if hwnd:
                u.SetWindowPos(hwnd, W.HWND(-2), 0, 0, 0, 0, 0x13)
                u.PostMessageW(hwnd, 0x10, 0, 0)
            try:
                app.wait(6)
            except subprocess.TimeoutExpired:
                app.terminate()
                app.wait(4)
            u.SetCursorPos(cursor.x, cursor.y)
            if previous and u.IsWindow(previous):
                u.SetForegroundWindow(previous)
            save()
    print(json.dumps({k: result.get(k) for k in ("passed", "back_click_returned", "failures")}, indent=2))
    return 0 if result.get("passed") else 1


if __name__ == "__main__":
    sys.exit(main())
