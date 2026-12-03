// SPDX-License-Identifier: GPL-3.0-or-later
//! v3 → v4 (WP-3D.01, ADR-0061): transcripts.
//!
//! v4 adds `Project.transcripts`, a map of transcripts keyed by `trn_…` id. A v3 document has
//! none, so **nothing is rewritten**: the version number alone changes. The step exists so that
//! a build that reads v3 refuses a document with transcripts ("saved by a newer version")
//! instead of keeping them in `extra` and saving a file whose captions point at words it cannot
//! show, or dropping them.

use serde_json::Value;

use super::{Migration, MigrationError};

/// The v3 → v4 migration.
pub(super) struct V3ToV4;

impl Migration for V3ToV4 {
    fn source_version(&self) -> u32 {
        3
    }

    fn description(&self) -> &'static str {
        "allows transcripts in the project (nothing in an older project changes)"
    }

    fn migrate(&self, _doc: &mut Value, _notes: &mut Vec<String>) -> Result<(), MigrationError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::json;

    use super::*;

    #[test]
    fn a_v3_document_is_not_rewritten() {
        let doc = json!({"meta": {"schema_version": 3}, "media": {}, "sequences": {}});
        let mut migrated = doc.clone();
        let mut notes = Vec::new();
        V3ToV4.migrate(&mut migrated, &mut notes).unwrap();
        assert_eq!(migrated, doc);
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(V3ToV4.source_version(), 3);
    }
}
