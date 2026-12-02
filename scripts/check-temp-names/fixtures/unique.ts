// SPDX-License-Identifier: GPL-3.0-or-later
// Temp names that cannot collide between processes: check-temp-names must report none of these.
// Never type-checked or run.
const dir = mkdtempSync(path.join(tmpdir(), "cutweave-export-"));
const picked = path.join(tmpdir(), `picked-${process.pid}.mp4`);
const inside = path.join(dir, "Electron.app");
const allowed = path.join(tmpdir(), "cutweave-fake"); // temp-names: allow — nothing creates it
