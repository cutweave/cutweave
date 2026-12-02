// SPDX-License-Identifier: GPL-3.0-or-later
// Planted fixed temp names for check-temp-names. A trailing marker names the leaf that must be
// reported on that line. Never type-checked or run.
const picked = path.join(tmpdir(), "picked.mp4"); // expect: picked.mp4
const other = path.join(os.tmpdir(), "fixed.json"); // expect: fixed.json
const nested = path.join(tmpdir(), "cutweave-fake", "three-clips"); // expect: cutweave-fake
