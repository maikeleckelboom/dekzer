"""Measure two automatic catalog reconciliations on an isolated private Windows desktop."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import time

from private_desktop import run, verify_worker
from qualify_music_browser import close, launch, profile, wait_for


class IoCounters(C.Structure):
    _fields_ = [(name, C.c_uint64) for name in
                ("read_ops", "write_ops", "other_ops", "read_bytes", "write_bytes", "other_bytes")]


def logical_reads(app):
    io = IoCounters()
    if not C.windll.kernel32.GetProcessIoCounters(W.HANDLE(int(app._handle)), C.byref(io)):
        raise C.WinError()
    return io.read_bytes


def machine_disk_reads():
    command = """(Get-CimInstance Win32_PerfRawData_PerfDisk_PhysicalDisk -Filter "Name='_Total'").DiskReadBytesPersec"""
    return int(subprocess.check_output(["pwsh", "-NoProfile", "-Command", command], text=True))


def personal_rows(db):
    return {table: sorted(db.execute(f"SELECT * FROM {table}"), key=repr)
            for table in ("playlists", "playlist_entries", "ratings", "likes")}


def measure(args):
    verify_worker()
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    catalog = out / "library.sqlite3"
    with sqlite3.connect(args.catalog.as_uri() + "?mode=ro", uri=True) as src, sqlite3.connect(catalog) as dst:
        src.backup(dst)
    (out / "analysis-settings.json").write_text('{"visible_previews":"analyzed_only"}')
    results = []
    with sqlite3.connect(catalog.as_uri() + "?mode=ro", uri=True) as db:
        initial = personal_rows(db)
        for tag in ("empty_receipts", "warm_receipts"):
            previous = {i: stamp for i, path, stamp in db.execute("SELECT id,path,scanned_at FROM roots")
                        if Path(path).is_dir()}
            if not previous:
                raise ValueError("This benchmark requires an online registered collection")
            physical = machine_disk_reads()
            start = time.monotonic()
            app = launch(args.exe, out, profile(None, 1000))
            try:
                wait_for(app, timeout=60)
                window = time.monotonic() - start
                samples = []
                settled = None
                while time.monotonic() - start < 300:
                    if app.poll() is not None:
                        raise RuntimeError(f"Player exited during reconciliation ({app.returncode})")
                    reads = logical_reads(app)
                    now = time.monotonic() - start
                    roots = dict(db.execute("SELECT id,scanned_at FROM roots"))
                    finished = sum(roots[i] != stamp for i, stamp in previous.items())
                    last = samples[-1]["logical_bytes"] if samples else None
                    samples.append(dict(s=round(now, 3), logical_bytes=reads, roots_finished=finished))
                    if finished == len(previous) and settled is None:
                        settled = now
                    if settled is not None and now > settled + 3 and last is not None and reads - last < 1024**2:
                        break
                    time.sleep(.5)
                else:
                    raise RuntimeError("Reconciliation did not settle within five minutes")
                disk_bytes = machine_disk_reads() - physical
                assert personal_rows(db) == initial
                cache = out / "Cache/music-cache-v2.sqlite3"
                with sqlite3.connect(cache.as_uri() + "?mode=ro", uri=True) as c:
                    receipts = c.execute("SELECT count(*) FROM catalog_verification").fetchone()[0]
                results.append(dict(run=tag, online_roots=len(previous), ready_s=round(window, 3),
                                    all_roots_scanned_s=round(settled, 3), process_logical_read_bytes=reads,
                                    machine_disk_read_bytes=disk_bytes, receipts=receipts,
                                    personal_rows_equal=True, samples=samples))
                (out / "catalog-io.json").write_text(json.dumps(results, indent=2))
            finally:
                close(app)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("catalog", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        measure(args)
    else:
        run([sys.executable, "-B", str(Path(__file__).resolve()), *sys.argv[1:], "--worker"], 720)
