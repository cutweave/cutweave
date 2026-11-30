// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-text`: text shaping, glyph atlas, rich text layout and text animators (wasm-safe).
//!
//! Fonts live in [`fonts`] (WP-3A.02) and shaping and rich-text layout in [`layout`]
//! (WP-3A.03), the MSDF glyph atlas in [`msdf`] (WP-3A.04); the text render pass and the
//! animators arrive in later work packages.

pub mod fonts;
pub mod layout;
pub mod msdf;
