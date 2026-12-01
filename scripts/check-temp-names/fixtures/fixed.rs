// SPDX-License-Identifier: GPL-3.0-or-later
// Planted fixed temp names for check-temp-names. A trailing marker on each line names the leaf
// that must be reported there; a line without one must not be reported. Never compiled.
fn directly() {
    let p = std::env::temp_dir().join("cw-fixed.mp4"); // expect: cw-fixed.mp4
}

fn through_a_bare_binding() {
    let dir = std::env::temp_dir();
    let a = dir.join("cw-alloc-a.mp4"); // expect: cw-alloc-a.mp4
}

fn a_placeholder_is_not_a_process_id() {
    let p = std::env::temp_dir().join(format!("cw-{}", tag())); // expect: cw-{}
}
