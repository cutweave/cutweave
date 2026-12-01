# SPDX-License-Identifier: GPL-3.0-or-later
"""Planted fixed temp names for check-temp-names. Never imported or run.

A trailing marker names the leaf that must be reported on that line.
"""
import os
import tempfile
from pathlib import Path
from tempfile import gettempdir

LOCK = os.path.join(tempfile.gettempdir(), "cutweave-gate.lock")  # expect: cutweave-gate.lock
JSON = Path(gettempdir()) / "fixed.json"  # expect: fixed.json
