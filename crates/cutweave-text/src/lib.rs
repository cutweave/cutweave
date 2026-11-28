// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-text`: text shaping, glyph atlas, rich text layout and text animators (wasm-safe).
//!
//! Fonts live in [`fonts`] (WP-3A.02); shaping, the glyph atlas and animators arrive in later
//! work packages.

pub mod fonts;

/// Returns the crate name; placeholder until real content lands.
#[must_use]
pub const fn crate_name() -> &'static str {
    "cutweave-text"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke() {
        assert_eq!(crate_name(), "cutweave-text");
    }
}
