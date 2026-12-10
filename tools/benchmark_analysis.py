"""Time scoped preparation and restart reuse in fresh, isolated analysis stores on Windows."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time

from benchmark_media import Memory


class IoCounters(C.Structure):
    _fields_ = [(name, C.c_uint64) for name in
                ("reads", "writes", "other", "read_bytes", "write_bytes", "other_bytes")]


def invoke(exe, profile, *args, sample=False):
    started = time.perf_counter()
    first = None
    samples = []
    receipt_ms = None
    receipt = b""
    with subprocess.Popen([exe, "analysis", *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          env=dict(os.environ, DEKZER_PROFILE_DIR=str(profile))) as proc:
        if args[0] == "submit":
            receipt = proc.stdout.readline()
            receipt_ms = round(1000 * (time.perf_counter() - started))
        if sample:
            with sqlite3.connect((profile / "dekzer-analysis.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
                while True:
                    finished = proc.poll() is not None
                    count = db.execute("SELECT count(*) FROM artifacts").fetchone()[0]
                    if count and first is None:
                        first = round(1000 * (time.perf_counter() - started))
                    if not samples or count != samples[-1][1]:
                        samples.append([round(1000 * (time.perf_counter() - started)), count])
                    if finished:
                        break
                    time.sleep(.025)
        output, error = proc.communicate()
        output = receipt + output
        elapsed = time.perf_counter() - started
        if proc.returncode:
            raise RuntimeError(error.decode(errors="replace"))
        mem, io = Memory(), IoCounters()
        mem.cb = C.sizeof(mem)
        times = [W.FILETIME() for _ in range(4)]
        handle = W.HANDLE(int(proc._handle))
        if not (C.windll.psapi.GetProcessMemoryInfo(handle, C.byref(mem), mem.cb)
                and C.windll.kernel32.GetProcessTimes(handle, *(C.byref(t) for t in times))
                and C.windll.kernel32.GetProcessIoCounters(handle, C.byref(io))):
            raise C.WinError()
    return dict(wall_ms=round(elapsed * 1000), cpu_ms=round(sum(
        (t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 10000),
        peak_working_bytes=mem.peak, read_bytes=io.read_bytes, write_bytes=io.write_bytes,
        durable_receipt_ms=receipt_ms, first_observed_artifact_ms=first, committed_samples=samples,
        worker_us=next((dict(zip(("admission","verify","open","decode_mix","extract","encode","publish"),json.loads(line[19:])))
                        for line in error.splitlines() if line.startswith(b"analysis-worker-us ")), None),
        result=[json.loads(line) for line in output.splitlines()])


def load_arguments(parser):
    parser.add_argument("--analysis-catalog", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--analysis-tracks", type=int, nargs="+", help="Prepare these tracks during the native journey")


def seed_load(args):
    if not args.analysis_catalog and not args.analysis_tracks:
        return
    if not (args.analysis_catalog and args.analysis_tracks):
        raise ValueError("Both --analysis-catalog and --analysis-tracks are required")
    target = args.output / "dekzer-library.sqlite3"
    if target.exists():
        raise ValueError("The analysis load requires a fresh qualification catalog")
    with sqlite3.connect(args.analysis_catalog.as_uri() + "?mode=ro", uri=True) as src, sqlite3.connect(target) as dst:
        src.backup(dst)
    invoke(args.exe, args.output, "workload", "parallel")
    result = invoke(args.exe, args.output, "submit", "interaction-load", "overview", "selection", *map(str, args.analysis_tracks))
    (args.output / "analysis-load.json").write_text(json.dumps(result, indent=2))
    with sqlite3.connect(args.output / "dekzer-analysis.sqlite3") as db:
        bound = db.execute("SELECT count(*) FROM members WHERE request=? AND job IS NOT NULL", (result["result"][0]["id"],)).fetchone()[0]
        if bound != len(set(args.analysis_tracks)):
            raise ValueError(f"Only {bound} of the requested load tracks have current catalog bindings")


def load_sample(args):
    if not args.analysis_tracks:
        return []
    with sqlite3.connect((args.output / "dekzer-analysis.sqlite3").as_uri() + "?mode=ro", uri=True) as db:
        return db.execute("""SELECT DISTINCT j.id,j.completed FROM jobs j JOIN members m ON m.job=j.id
            JOIN requests r ON m.request=r.id WHERE r.token='interaction-load' AND j.state='running'""").fetchall()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, help="dekzer-cli.exe, built with the qualification feature")
    parser.add_argument("catalog", type=Path, help="Existing isolated dekzer-library.sqlite3")
    parser.add_argument("profile", type=Path, help="A new, dedicated output directory")
    parser.add_argument("ids", nargs="+", type=int)
    parser.add_argument("--product", choices=("all", "separate", "preview", "overview", "summary"), default="preview")
    parser.add_argument("--lanes", type=int, choices=(1, 2))
    args = parser.parse_args()
    exe, profile = args.exe.resolve(strict=True), args.profile.resolve()
    profile.mkdir(parents=True, exist_ok=False)
    if args.lanes:
        (profile / "analysis-settings.json").write_text(json.dumps({"limits": {"cpu_lanes": args.lanes}}))
    with sqlite3.connect(args.catalog.resolve(strict=True).as_uri() + "?mode=ro", uri=True) as source:
        with sqlite3.connect(profile / "dekzer-library.sqlite3") as copy:
            source.backup(copy)
        placeholders = ",".join("?" for _ in args.ids)
        count, duration = source.execute(
            f"SELECT count(*),sum(duration) FROM tracks WHERE id IN ({placeholders})", args.ids).fetchone()
        assert count == len(set(args.ids))
    if args.lanes:
        invoke(exe, profile, "workload", "parallel" if args.lanes > 1 else "single")
    stats = dict(binary_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(), product=args.product,
                 tracks=count, audio_seconds=duration, lanes=args.lanes or 1)
    for cache in ("cold", "restart"):
        products = ("preview", "overview", "summary") if args.product == "separate" else (args.product,)
        receipts = [invoke(exe, profile, "submit", f"{cache}-{product}", product, "selection", *map(str, args.ids))
                    for product in products]
        submit = receipts[-1]
        run = invoke(exe, profile, "run", str(submit["result"][0]["id"]), sample=True)
        with sqlite3.connect(profile / "dekzer-analysis.sqlite3") as db:
            attempts = db.execute("SELECT sum(attempt) FROM jobs").fetchone()[0]
            digests = sorted(hashlib.sha256(r[0]).hexdigest() for r in db.execute("SELECT data FROM artifacts"))
        stats[cache] = dict(submit=submit, submissions=receipts, run=run, attempts=attempts, artifact_sha256=digests)
        if args.product in ("all", "separate"):
            assert len(digests) == 3 * count, f"Missing track products: {profile}"
        if cache == "restart":
            assert attempts == stats["cold"]["attempts"] and digests == stats["cold"]["artifact_sha256"]
        (profile / "measurements.json").write_text(json.dumps(stats, indent=2))
        if run["result"][-1]["fulfilled"] != count:
            raise RuntimeError(f"Incomplete workload; inspect {profile / 'measurements.json'}")
    with sqlite3.connect(profile / "dekzer-analysis.sqlite3") as db:
        stats["artifacts"] = db.execute(
            "SELECT product,count(*),sum(length(data)) FROM artifacts GROUP BY product").fetchall()
        stats["attempts"] = db.execute("SELECT sum(attempt) FROM jobs").fetchone()[0]
        stats["bound_audio_seconds"] = db.execute("""SELECT sum(1.0*(json_extract(j.spec,'$.end')-json_extract(j.spec,'$.first'))/
            json_extract(j.spec,'$.stream.rate')) FROM members m JOIN jobs j ON j.id=m.job WHERE m.request=?""",
            (stats["cold"]["submit"]["result"][0]["id"],)).fetchone()[0]
    (profile / "measurements.json").write_text(json.dumps(stats, indent=2))
    print(profile / "measurements.json")


if __name__ == "__main__":
    main()
