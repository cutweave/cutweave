// SPDX-License-Identifier: GPL-3.0-or-later
//! The fonts text is laid out and drawn with (WP-3A.05): the process's catalog plus the fonts a
//! project imported.
//!
//! A font id is a position in one font set, so the renderer has to be told when the set changes
//! (it then remaps the glyph atlas onto the new ids rather than forgetting it; #323). The same
//! [`Arc`] must therefore come back for as long as nothing changed, so that it is not told
//! needlessly: [`DocFonts`] keeps the last set and rebuilds it only when the catalog published a
//! new snapshot (the background system scan finished) or the project's font files changed.

use std::sync::{Arc, Mutex, PoisonError};

use cutweave_model::Project;
use cutweave_ops::font::{catalog, project_fonts};
use cutweave_text::fonts::FontDb;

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
