// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-plugins`: the plugin manager (arch §15). This is the v0 skeleton of WP-3B.01:
//!
//! - **Manifest** ([`Manifest`], [`parse_manifest`]): `cutweave-plugin.toml` v0, the subset of
//!   research/07 §7 that first-party content needs: `id`, `version`, `license`, `host_api` and
//!   `[[contributes.*]]` tables for effects, compositions, caption styles, text presets, packs,
//!   clip animations and filters. Specified in `docs/reference/plugin-manifest.md`; JSON Schema
//!   in `schema/plugin-manifest.json` ([`manifest_schema`]).
//! - **Discovery** ([`PluginRoot`]): every folder with a `cutweave-plugin.toml` directly inside
//!   the bundled `plugins/` folder and the user's plugin folder.
//! - **Contribution files** ([`ContributionKind`]): each contribution names its own file
//!   (`effect.toml`, `filter.toml`, `text-preset.json`, …). Its head (`id`, `name`, tags, the
//!   kind's discriminator) is checked against the kind's JSON Schema ([`kind_schema`]); the
//!   work package that owns a kind tightens its schema (WP-4A.01 `effect.toml`, WP-3B.05
//!   `composition.toml`, WP-3E.03 caption styles, WP-3C.05 text presets, WP-3G.01 packs,
//!   WP-4E.01 clip animations, WP-4D.01 filters).
//! - **Registry** ([`ContributionRegistry`], alias [`Registry`]): the typed contributions of
//!   every loaded plugin, [`PluginRef`] resolution (`"cutweave.fx.gaussian-blur@1"`) with a
//!   [`Placeholder`] for what is not installed, the project's [`PluginPin`]s
//!   ([`ContributionRegistry::check_pins`]) and the hot-reload hook
//!   [`ContributionRegistry::reload`]. [`SharedRegistry`] publishes snapshots lock-free.
//! - **Problems** ([`Diagnostic`]): every problem names its file and, where the file says it,
//!   the line and column.
//! - **Commands** ([`commands`]): the `plugin.list` and `plugin.describe` engine readers (MCP
//!   catalog), and the events `plugin.changed` and `plugin.missing`.
//!
//! No WASM host, permissions, signing or distribution yet: Phase 6 extends this crate (the
//! public types are `#[non_exhaustive]` where they will grow).

pub mod commands;
mod diagnostic;
mod discovery;
mod ids;
mod kinds;
mod manifest;
mod registry;
mod spans;

pub use commands::{EVENTS, PluginCtx, PluginDescribe, PluginList, register};
pub use cutweave_model::{PluginPin, PluginRef, PluginRefError};
pub use diagnostic::{Diagnostic, DiagnosticCode, Severity};
pub use discovery::{PluginRoot, PluginSource};
pub use ids::{ContributionId, License, PluginId, PluginVersion, RelPath, VersionRequirement};
pub use kinds::{ContributionKind, kind_schema, kind_schemas};
pub use manifest::{
    Contributes, ContributionDecl, HOST_API, MANIFEST_FILE, MANIFEST_SCHEMA, Manifest,
    host_api_version, manifest_schema, parse_manifest,
};
pub use registry::{
    Contribution, ContributionRegistry, MissingPlugin, MissingReason, Placeholder,
    PlaceholderReason, Plugin, PluginChange, PluginStatus, Resolution, SharedRegistry,
};

/// The contribution registry under the name the WBS interface uses
/// (`cutweave_plugins::Registry`). Not to be confused with the command registry,
/// `cutweave_commands::Registry`.
pub type Registry = ContributionRegistry;

/// Returns the crate name.
#[must_use]
pub const fn crate_name() -> &'static str {
    "cutweave-plugins"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke() {
        assert_eq!(crate_name(), "cutweave-plugins");
    }
}
