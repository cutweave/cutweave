# SPDX-License-Identifier: GPL-3.0-or-later
"""Temp names that cannot collide between processes. check-temp-names must report none of these.

Never imported or run.
"""
import os
import tempfile

LOCK = os.path.join(tempfile.gettempdir(), "cw-gate.lock")  # temp-names: allow — one such lock
PER_RUN = os.path.join(tempfile.gettempdir(), f"cw-{os.getpid()}.json")
SCRATCH = tempfile.mkdtemp(prefix="cw-")
# os.path.join(tempfile.gettempdir(), "in-a-comment.lock")
