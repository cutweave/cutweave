// SPDX-License-Identifier: GPL-3.0-or-later
// Fixed names with a stated reason, and names that live only in comments: check-temp-names must
// report none of these. Never compiled.
fn the_marker_on_the_line() {
    let p = std::env::temp_dir().join("cw-gone.mp4"); // temp-names: allow — nothing creates it
}

fn the_marker_on_the_line_above() {
    // temp-names: allow — nothing creates it
    let p = std::env::temp_dir().join("cw-gone-2.mp4");
}

// A fixed name inside a comment is not code:
// let dir = std::env::temp_dir().join("in-a-line-comment");
/* let dir = std::env::temp_dir().join("in-a-block-comment"); */
