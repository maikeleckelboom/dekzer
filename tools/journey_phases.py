"""Run a native journey's phases by name and record what each cost.

A journey declares its phases in order. `--phases a,b` runs a subset, for
example to repeat one expensive phase while working on it; the report then
says `complete: false`, because only a run of every phase qualifies. Each
phase records its wall time and how many player processes it launched, and
a failure records the phase that failed before the error propagates.
"""
import json
import time

import qualify_music_browser


def selection(text, names):
    """Parse a --phases value against the journey's phase names."""
    if not text:
        return list(names)
    chosen = [name.strip() for name in text.split(",") if name.strip()]
    if not chosen:
        raise SystemExit("Select at least one journey phase")
    unknown = [name for name in chosen if name not in names]
    if unknown:
        raise SystemExit(f"Unknown phases {unknown}; choose from {list(names)}")
    return [name for name in names if name in chosen]


class Phases:
    def __init__(self, names, selected, result, path):
        self.names, self.selected, self.result, self.path = list(names), list(selected), result, path
        result["phases"] = {}
        result["selected_phases"] = self.selected
        result["complete"] = False
        self.started = time.perf_counter()

    def run(self, name, action, *args, **kwargs):
        """Run phase `name` if selected; return its value, or None when skipped."""
        assert name in self.names, name
        if name not in self.selected:
            return None
        launches = qualify_music_browser.launches
        start = time.perf_counter()
        record = self.result["phases"].setdefault(name, {})
        try:
            return action(*args, **kwargs)
        except BaseException:
            record["failed"] = True
            raise
        finally:
            record["seconds"] = round(time.perf_counter() - start, 2)
            record["launches"] = qualify_music_browser.launches - launches
            self.write()

    def finish(self):
        """Mark the run complete when every phase ran; write the report."""
        recorded = self.result["phases"]
        missing = [name for name in self.selected if name not in recorded or recorded[name].get("failed")]
        self.result["complete"] = not missing and self.selected == self.names
        self.result["seconds"] = round(time.perf_counter() - self.started, 2)
        self.write()
        if missing:
            raise RuntimeError(f"Journey phases did not finish: {', '.join(missing)}")

    def write(self):
        self.path.write_text(json.dumps(self.result, indent=2), encoding="utf-8")
