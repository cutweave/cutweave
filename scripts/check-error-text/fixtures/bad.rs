// SPDX-License-Identifier: GPL-3.0-or-later
//! Planted error messages that quote text from outside the engine (#347). Not compiled, and
//! outside `crates/`, so the lint's own repository scan never reads it: `--self-test` does.
//!
//! Every line marked `expect: error-text` must be reported.

fn a_path_in_the_message(path: &str) -> Result<(), CmdError> {
    // expect: error-text
    Err(CmdError::invalid("/path", format!("`{path}` must be absolute")))
}

fn a_name_in_the_message(track: &Track) -> CmdError {
    CmdError::invalid(
        "/track",
        // expect: error-text
        format!("track `{}` is locked", track.name),
    )
}

fn a_displayed_folder(dir: &Path, e: &std::io::Error) -> CmdError {
    // expect: error-text
    CmdError::internal(format!("cannot create `{}`: {e}", dir.display()))
}

fn a_continued_literal(path: &str) -> CmdError {
    CmdError::invalid(
        "/path",
        // expect: error-text
        format!(
            "`{path}` is outside the folders you may write to; ask the user to allow the \
             folder, or choose another one"
        ),
    )
}

fn through_a_local_helper(name: &str) -> Result<(), CmdError> {
    let invalid = |msg: String| CmdError::invalid("/name", msg);
    // expect: error-text
    Err(invalid(format!("there is already a collection named `{name}`")))
}

/// A `-> String` helper of a file that builds errors: its text is a message one hop later.
fn in_the_way(seq: &Sequence, track: TrackId, item: &Item) -> String {
    // expect: error-text
    format!(
        "item `{}` on track `{}` is in the way",
        item.id(),
        track_name(seq, track)
    )
}

/// A nested error's own text (#368): read as a crate with every `NESTED` type.
fn a_path_in_a_media_error(path: String, message: String) -> MediaError {
    MediaError::Unsupported {
        path: None,
        // expect: error-text
        message: format!("`{path}`: {message}"),
    }
}

fn a_name_in_a_model_error(name: &str) -> TextError {
    // expect: error-text
    TextError::new("/style/name", format!("unknown style `{name}`"))
}

fn _unused() -> CmdError {
    CmdError::internal("x")
}
