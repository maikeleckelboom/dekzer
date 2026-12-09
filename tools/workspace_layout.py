"""The docking layout version that journey workspaces write.

The shell restores only a layout with its own `LAYOUT_VERSION` and
otherwise opens its default workspace, so a stale value silently runs a
journey against the default layout. `test_workspace_layout.py` keeps the
two equal.
"""
LAYOUT_VERSION = 4
