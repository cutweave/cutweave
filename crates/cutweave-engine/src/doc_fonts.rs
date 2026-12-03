// SPDX-License-Identifier: GPL-3.0-or-later
//! The fonts text is laid out and drawn with (WP-3A.05): the process's catalog plus the fonts a
//! project imported.
//!
//! A font id is a position in one font set, so the renderer has to be told when the set changes
//! (it then remaps the glyph atlas onto the new ids rather than forgetting it; #323). The same
//! [`Arc`] must therefore come back for as long as nothing changed, so that it is not told
//! needlessly: [`DocFonts`] keeps the last set and rebuilds it only when the catalog published a
//! new snapshot (the background system scan finished) or the project's font files changed.
//!
//! # The system scan (#429)
//!
//! The catalog loads the bundled set at once and scans the system fonts in the background, which
//! takes a second or more on a machine with many fonts (it is not indexed yet). A title laid out
//! before the scan publishes is laid out with fewer fonts: a family that is a system font falls
//! back, and on a build without the bundled set (fonts never fetched, a binary copied on its own)
//! there is no font at all, so the title was not drawn. Two rules close that gap:
//!
//! - **Agents' frames and exports wait for the scan** ([`wait_for_system_fonts`], at most
//!   [`FONT_SCAN_WAIT`]): `render.frame` and an export of the same document give the same
//!   pixels whenever they are asked for (arch §8, deterministic per frame).
//! - **The preview never waits**: a GUI engine starts the scan when it starts and draws the
//!   frame on screen again when the scan publishes (`FullSubsystems::warm_fonts`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cutweave_model::{Project, TrackKind};
use cutweave_ops::font::{catalog, project_fonts};
use cutweave_text::fonts::FontDb;

/// How long `render.frame` and an export wait for the background scan of the system fonts
/// before they lay text out without it.
pub const FONT_SCAN_WAIT: Duration = Duration::from_secs(30);

/// Waits until the background scan of the system fonts has published, at most
/// [`FONT_SCAN_WAIT`] (see the module docs). Returns at once when it has, which is one atomic
/// load; starts the scan when nothing has yet.
pub fn wait_for_system_fonts() {
    let began = Instant::now();
    if !catalog().wait_scanned(FONT_SCAN_WAIT) {
        tracing::warn!(
            waited_ms = crate::startup::ms(began.elapsed()),
            "the system font scan did not finish in time: text is laid out with the fonts found so far"
        );
    } else if began.elapsed() > Duration::from_millis(100) {
        tracing::info!(
            waited_ms = crate::startup::ms(began.elapsed()),
            "a frame waited for the system font scan"
        );
    }
}

/// Whether `doc` has a text item on any sequence.
#[must_use]
pub fn has_text(doc: &Project) -> bool {
    doc.sequences.values().any(|s| {
        s.tracks_in_order()
            .any(|t| t.kind == TrackKind::Text && t.items.iter().next().is_some())
    })
}

/// The cached font set of one document.
#[derive(Default)]
pub struct DocFonts {
    last: Mutex<Option<Entry>>,
}

struct Entry {
    /// The catalog snapshot the set was built on.
    base: Arc<FontDb>,
    /// The content hashes of the project's font assets.
    assets: Vec<String>,
    fonts: Arc<FontDb>,
}

impl std::fmt::Debug for DocFonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocFonts").finish_non_exhaustive()
    }
}

impl DocFonts {
    /// The font set for `doc` (project font files are read from the paths the document records;
    /// a missing or changed file is left out).
    #[must_use]
    pub fn get(&self, doc: &Project) -> Arc<FontDb> {
        let base = catalog().snapshot();
        let assets: Vec<String> = doc.assets.fonts.values().map(|a| a.hash.clone()).collect();
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(e) = last.as_ref()
            && Arc::ptr_eq(&e.base, &base)
            && e.assets == assets
        {
            return Arc::clone(&e.fonts);
        }
        let fonts = if assets.is_empty() {
            // No project fonts: the catalog's snapshot is the set.
            Arc::clone(&base)
        } else {
            Arc::new(project_fonts(doc, &base, None).db)
        };
        *last = Some(Entry {
            base,
            assets,
            fonts: Arc::clone(&fonts),
        });
        fonts
    }
}
