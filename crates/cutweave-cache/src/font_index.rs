// SPDX-License-Identifier: GPL-3.0-or-later
//! The font scan's index in `cache.sqlite` (WP-3A.02; table `font_index`, migration 4).
//!
//! `cutweave-text` scans the font folders and keeps what it learned about each file (names,
//! weight, style) as one blob per folder set, so the next start only lists the folders and
//! parses the files that changed. [`CacheDb`] is its [`IndexStore`]. The blob is a few hundred
//! kilobytes at most and is rebuilt on any problem, so it is not part of the size accounting
//! or the LRU: a failed read is a miss and a failed write is logged and ignored.

use cutweave_text::fonts::scan::IndexStore;
use rusqlite::{OptionalExtension, params};

use crate::CacheDb;

impl IndexStore for CacheDb {
    fn load(&self, key: &str) -> Option<Vec<u8>> {
        let conn = self.lock();
        match conn
            .query_row(
                "SELECT blob FROM font_index WHERE key = ?1",
                params![key],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()
        {
            Ok(blob) => blob,
            Err(e) => {
                tracing::warn!("font index not read from cache.sqlite: {e}");
                None
            }
        }
    }

    fn save(&self, key: &str, blob: &[u8]) {
        let conn = self.lock();
        if let Err(e) = conn.execute(
            "INSERT OR REPLACE INTO font_index (key, bytes, blob) VALUES (?1, ?2, ?3)",
            params![key, i64::try_from(blob.len()).unwrap_or(i64::MAX), blob],
        ) {
            tracing::warn!("font index not saved to cache.sqlite: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cutweave_text::fonts::{FontDb, FontSource};

    #[test]
    fn the_font_index_survives_reopening_the_database() {
        let dir = std::env::temp_dir().join(format!("cutweave-font-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fonts = dir.join("fonts");
        std::fs::create_dir_all(&fonts).expect("dir");
        let font = include_bytes!("../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");
        std::fs::write(fonts.join("a.ttf"), font).expect("font");
        let path = dir.join("cache.sqlite");

        let first = CacheDb::open(&path).expect("open");
        let mut db = FontDb::new();
        let cold = db.add_dirs(
            std::slice::from_ref(&fonts),
            FontSource::System,
            Some(&first),
        );
        assert_eq!((cold.parsed, cold.reused), (1, 0));
        drop(first);

        let second = CacheDb::open(&path).expect("reopen");
        let mut db = FontDb::new();
        let warm = db.add_dirs(
            std::slice::from_ref(&fonts),
            FontSource::System,
            Some(&second),
        );
        assert_eq!(
            (warm.parsed, warm.reused, db.len()),
            (0, 1, 1),
            "answered by cache.sqlite"
        );
        assert!(second.load("no such key").is_none());
        drop(second);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
