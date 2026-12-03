// SPDX-License-Identifier: GPL-3.0-or-later
//! Error messages that keep the engine's own words, and the shapes the lint must not report
//! (#347). Not compiled, and outside `crates/`, so only `--self-test` reads it.

fn the_path_goes_in_quoted(path: &str) -> CmdError {
    CmdError::invalid("/path", "the path must be absolute").quoting(QuotedText::path(path))
}

fn the_track_is_named_by_its_id(track: &Track) -> CmdError {
    CmdError::invalid("/track", format!("track `{}` is locked", track.id))
}

fn a_pointer_is_engine_text(i: usize, path: &str) -> CmdError {
    // The format string builds a JSON Pointer into the caller's own params, not a sentence.
    CmdError::invalid(format!("/paths/{i}{path}"), "no readable file there")
}

fn an_enum_names_itself(mode: PlacementMode, other: PlacementMode) -> CmdError {
    CmdError::invalid(
        "/mode",
        format!("`{}` and `{}` disagree; give one of them", mode.name(), other.name()),
    )
}

fn a_constant_is_engine_text() -> CmdError {
    CmdError::invalid("/hw", format!("not an encoder name ({MAX_NAME_CHARS} chars at most)"))
}

fn an_associated_const_is_engine_text() -> CmdError {
    CmdError::internal(format!("`{}` must run with a context", E::SPEC.name))
}

fn a_nested_error_is_not_interpolated_text(e: &std::io::Error) -> CmdError {
    // `io::Error` does not carry the path it failed on, so this is the engine's own text.
    CmdError::internal(format!("cannot create the recordings folder of the project: {e}"))
}

fn a_marked_site(name: &str) -> CmdError {
    // error-text: allow a registry command name
    CmdError::unsupported(format!("`{name}` acts on engine state"))
}

/// A nested error keeps the path in its own field (#368), and a parameter's pointer is ours.
fn a_media_error_with_its_path_in_a_field(path: String, e: Error) -> MediaError {
    MediaError::Backend {
        path: Some(path),
        message: format!("writing the file failed: {e}"),
    }
}

fn a_keyframe_rule_at_a_pointer(pointer: &str) -> KeyframeError {
    KeyframeError::rule(KeyframeRule::Kf3, format!("{pointer}/t"), "not an integer flick time")
}

/// A `-> String` helper that builds a path rather than a message: the lint reads it (its file
/// builds errors), so it carries a marker, exactly as the real path builders do.
fn not_an_error_at_all(dir: &str, name: &str) -> String {
    // error-text: allow builds a file path, not a message
    format!("{dir}/{name}")
}
