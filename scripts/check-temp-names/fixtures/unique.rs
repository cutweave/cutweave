// SPDX-License-Identifier: GPL-3.0-or-later
// Temp names that cannot collide between processes: check-temp-names must report none of these.
// Never compiled, so the identifiers need not exist.
fn per_process_with_constant_leaves_under_it() {
    let d = std::env::temp_dir().join(format!("cw-{}", std::process::id()));
    let file = d.join("tone.wav");
    let meta = d.join(".cutweave").join("journal");
}

fn the_process_id_two_lines_below() {
    let d = std::env::temp_dir().join(format!(
        "cw-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
}

fn a_temp_dir_handle() {
    let dir = TempDir::new().unwrap();
    let f = dir.path().join("a.mp4");
}

fn a_bare_binding_with_a_process_id_leaf() {
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    let a = dir.join(format!("cw-alloc-{pid}-a.mp4"));
}

// A later `let dir = …` of anything else takes the name back, so the constant leaf under this
// per-process `dir` is not a finding even though a bare binding above made `dir` a temp root.
fn a_later_binding_takes_the_name_back() {
    let dir = std::env::temp_dir().join(format!("cw-{}", std::process::id()));
    let f = dir.join("tone.wav");
}

fn the_temp_dir_itself_with_nothing_joined() {
    let free = free_space(&std::env::temp_dir()).expect("the OS reports free space");
    let e = sounds(Some(std::env::temp_dir())).write(id).unwrap_err();
}

fn repo_local_scratch_is_out_of_scope() {
    let d = workspace_root().join("target").join("tmp").join("bench-scratch");
}
