"""Query a native window through Windows UI Automation.

Every journey reads controls through `window_query`. A query that fails
raises `QueryError` with PowerShell's diagnostics; only a query that ran to
completion returns lines, so an empty list means the window showed nothing
that matched, never that the query broke. Scripts stop at their first
error, including .NET exceptions PowerShell would otherwise report and
continue past. A lookup that throws `MISSING` raises `MissingControl`: the
only error a check for absence may accept.
"""
import os
import subprocess

PRELUDE = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$root = [Windows.Automation.AutomationElement]::FromHandle([IntPtr][long]$env:DEKZER_WINDOW)
"""


# Control lookups throw this when a named control is absent.
MISSING = "Missing native control"


class QueryError(Exception):
    """A UI Automation query that did not complete. Deliberately not a
    RuntimeError: journeys catch those as timeouts, and a broken query must
    never read as one."""


class MissingControl(QueryError):
    """The query completed and the window has no such control."""


def window_query(hwnd, script, *, timeout=30, **env):
    """Run `script` with `$root` bound to the window `hwnd`; return its output lines."""
    environment = dict(os.environ, DEKZER_WINDOW=str(int(hwnd)), **{k: str(v) for k, v in env.items()})
    try:
        probe = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", PRELUDE + script],
                               env=environment, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                               timeout=timeout, text=True, encoding="utf-8", errors="replace", capture_output=True)
    except subprocess.TimeoutExpired as error:
        raise QueryError(f"UI Automation query timed out after {timeout} s") from error
    if probe.returncode != 0:
        detail = "\n".join(probe.stderr.strip().splitlines()[-8:]) or "no diagnostics"
        if MISSING in probe.stderr:
            raise MissingControl(detail)
        raise QueryError(f"UI Automation query failed with exit status {probe.returncode}:\n{detail}")
    return probe.stdout.splitlines()
