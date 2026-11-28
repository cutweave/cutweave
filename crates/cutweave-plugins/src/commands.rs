// SPDX-License-Identifier: GPL-3.0-or-later
//! The `plugin` namespace (WP-3B.01; arch §5.1, §15): the read-only engine commands
//! `plugin.list` and `plugin.describe` over a [`PluginCtx`] (the engine's registry snapshot and
//! the open project's pins), and the events [`EVENTS`].
//!
//! Plugins are engine state, not document state, so these are engine readers like `job.list`:
//! `readOnlyHint`, idempotent, never journaled. Both are MCP catalog commands (reached with
//! `cutweave_query`); no core tool is added.

use std::{collections::BTreeMap, sync::Arc};

use cutweave_commands::{
    Annotations, CmdError, CommandSpec, Described, EngineCommand, EntryKind, McpExposure,
    Registrable, Registry, RegistryError, ResourceKind, Scope, wire,
};
use cutweave_model::{PluginPin, PluginRef};

use crate::{
    diagnostic::Diagnostic,
    discovery::PluginSource,
    kinds::ContributionKind,
    manifest::HOST_API,
    registry::{
        Contribution, ContributionRegistry, MissingPlugin, MissingReason, Plugin, PluginStatus,
    },
};

/// `(name, summary)` of the events the engine sends for plugins (joined into
/// `schema/events.json`).
pub const EVENTS: &[(&str, &str)] = &[
    (
        "plugin.changed",
        "Installed plugins changed (a reload added, updated or removed some); payload: their ids",
    ),
    (
        "plugin.missing",
        "The opened project uses a plugin that is not installed or not compatible; it shows as a placeholder; payload: the plugin, its pinned version and why",
    ),
];

/// Registers `plugin.list` and `plugin.describe`.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<PluginList>()?
        .register::<PluginDescribe>()?;
    Ok(())
}

/// What the `plugin.*` readers run against.
#[derive(Clone, Debug, Default)]
pub struct PluginCtx {
    /// The registry as it is now.
    pub registry: Arc<ContributionRegistry>,
    /// The open project's pins (`Project::plugins`), empty when none.
    pub pins: BTreeMap<String, PluginPin>,
}

/// The spec of a read-only engine command (the `#[command]` macro cannot declare one).
const fn reader(name: &'static str, summary: &'static str, rust_type: &'static str) -> CommandSpec {
    CommandSpec {
        name,
        summary,
        kind: EntryKind::Engine,
        undoable: false,
        view: false,
        scope: Scope::Any,
        mcp: McpExposure::Catalog,
        annotations: Annotations {
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type,
    }
}

// ----- wire types ----------------------------------------------------------------------------

/// A contribution in a listing.
#[wire]
pub struct ContributionSummary {
    /// What it is.
    pub kind: ContributionKind,
    /// Its id.
    pub id: String,
    /// How a project names it: `id@version` (e.g. `cutweave.fx.gaussian-blur@1`).
    #[serde(rename = "ref")]
    pub reference: String,
    /// The name shown in the app.
    #[serde(default)]
    pub name: Option<String>,
    /// The kind's discriminator: an effect's `effect`, `transition`, `generator` or `blend`, a
    /// pack's `sticker`, `music`, …, a clip animation's `in`, `out` or `combo`.
    #[serde(default)]
    pub subkind: Option<String>,
}

/// A plugin in a listing: one installed, or a placeholder for one the open project uses.
#[wire]
pub struct PluginSummary {
    /// The plugin id (for a folder whose manifest has no valid id, the folder name).
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub name: Option<String>,
    /// Its version (for a missing plugin: the version the project pins).
    #[serde(default)]
    pub version: Option<String>,
    /// `loaded`, `failed` (manifest errors), `shadowed` (installed twice, the other copy is
    /// used) or `missing` (the open project uses it; not installed or not compatible).
    pub status: PluginStatus,
    /// Bundled with Cutweave or from the user's plugin folder (none for a missing plugin).
    #[serde(default)]
    pub source: Option<PluginSource>,
    /// Why a missing plugin is missing.
    #[serde(default)]
    pub missing: Option<MissingReason>,
    /// Its registered contributions.
    pub contributions: Vec<ContributionSummary>,
    /// How many load problems it has; `plugin.describe` lists them.
    pub problems: u32,
}

/// Result of `plugin.list`.
#[wire]
pub struct PluginListOutput {
    /// The plugin host API this Cutweave provides (manifests' `host_api` must match it).
    pub host_api: String,
    /// The plugins: installed ones by id, then placeholders for the missing ones.
    pub plugins: Vec<PluginSummary>,
}

/// A contribution in full.
#[wire]
pub struct ContributionDetail {
    /// What it is.
    pub kind: ContributionKind,
    /// The plugin layer (arch §15): `L0` data, `L1` GPU effect, `L1.5` composition.
    pub layer: String,
    /// Its id.
    pub id: String,
    /// Its interface version.
    pub version: u32,
    /// How a project names it (`id@version`).
    #[serde(rename = "ref")]
    pub reference: String,
    /// The name shown in the app.
    #[serde(default)]
    pub name: Option<String>,
    /// Its description.
    #[serde(default)]
    pub description: Option<String>,
    /// Search tags.
    pub tags: Vec<String>,
    /// The kind's discriminator (see `plugin.list`).
    #[serde(default)]
    pub subkind: Option<String>,
    /// Its file as the manifest names it.
    pub path: String,
    /// Its file on disk.
    pub file: String,
}

/// A plugin in full.
#[wire]
pub struct PluginDetail {
    /// The plugin id (or the folder name; see `plugin.list`).
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub name: Option<String>,
    /// Its version (for a missing plugin: the pinned one).
    #[serde(default)]
    pub version: Option<String>,
    /// `loaded`, `failed`, `shadowed` or `missing`.
    pub status: PluginStatus,
    /// Bundled or the user's.
    #[serde(default)]
    pub source: Option<PluginSource>,
    /// Why a missing plugin is missing.
    #[serde(default)]
    pub missing: Option<MissingReason>,
    /// The version the open project pins, if it pins this plugin.
    #[serde(default)]
    pub pinned: Option<String>,
    /// The SPDX licence.
    #[serde(default)]
    pub license: Option<String>,
    /// Its description.
    #[serde(default)]
    pub description: Option<String>,
    /// Its authors.
    pub authors: Vec<String>,
    /// Where its source lives.
    #[serde(default)]
    pub repository: Option<String>,
    /// The host API versions it works with (`host_api`).
    #[serde(default)]
    pub host_api: Option<String>,
    /// The plugin folder.
    #[serde(default)]
    pub dir: Option<String>,
    /// Its registered contributions.
    pub contributions: Vec<ContributionDetail>,
    /// Its load problems, with file, line and column.
    pub diagnostics: Vec<Diagnostic>,
}

/// Result of `plugin.describe`.
#[wire]
pub struct PluginDescribeOutput {
    /// The plugin.
    pub plugin: PluginDetail,
    /// The contribution asked for, when `id` named one.
    #[serde(default)]
    pub contribution: Option<ContributionDetail>,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn summary_of(c: &Contribution) -> ContributionSummary {
    ContributionSummary {
        kind: c.kind,
        id: c.id.to_string(),
        reference: c.reference.to_string(),
        name: c.name.clone(),
        subkind: c.subkind.clone(),
    }
}

fn detail_of(c: &Contribution) -> ContributionDetail {
    ContributionDetail {
        kind: c.kind,
        layer: c.kind.layer().to_owned(),
        id: c.id.to_string(),
        version: c.version.get(),
        reference: c.reference.to_string(),
        name: c.name.clone(),
        description: c.description.clone(),
        tags: c.tags.clone(),
        subkind: c.subkind.clone(),
        path: c.path.to_string(),
        file: c.file.display().to_string(),
    }
}

fn plugin_detail(p: &Plugin, pins: &BTreeMap<String, PluginPin>) -> PluginDetail {
    let m = p.manifest();
    let label = p.label();
    PluginDetail {
        pinned: pins.get(&label).map(|pin| pin.version.clone()),
        id: label,
        name: m.map(|m| m.name.clone()),
        version: p.version().map(ToString::to_string),
        status: p.status(),
        source: Some(p.source()),
        missing: None,
        license: m.map(|m| m.license.to_string()),
        description: m.and_then(|m| m.description.clone()),
        authors: m.map_or_default(|m| m.authors.clone()),
        repository: m.and_then(|m| m.repository.clone()),
        host_api: m.map(|m| m.host_api.to_string()),
        dir: Some(p.dir().display().to_string()),
        contributions: p.contributions().map(detail_of).collect(),
        diagnostics: p.diagnostics().cloned().collect(),
    }
}

fn missing_detail(m: &MissingPlugin) -> PluginDetail {
    PluginDetail {
        id: m.plugin.clone(),
        name: m.name.clone(),
        version: Some(m.version.clone()),
        status: PluginStatus::Missing,
        source: None,
        missing: Some(m.reason),
        pinned: Some(m.version.clone()),
        license: None,
        description: None,
        authors: Vec::new(),
        repository: None,
        host_api: None,
        dir: None,
        contributions: Vec::new(),
        diagnostics: Vec::new(),
    }
}

// ----- plugin.list ---------------------------------------------------------------------------

/// Lists the installed plugins (bundled with Cutweave and from the user's plugin folder) and
/// what each contributes: effects and transitions, compositions, caption styles, text presets,
/// asset packs, clip animations and filters, each with the `ref` a project uses for it
/// (`cutweave.fx.gaussian-blur@1`). Plugins that failed to load are listed with a problem
/// count (`plugin.describe` shows the problems); a plugin the open project uses but this
/// installation lacks is listed as `missing`. `kind` keeps only plugins contributing that kind
/// and only those contributions; `query` matches ids, names and tags (case-insensitive).
#[wire]
pub struct PluginList {
    /// Only this kind of contribution (`effect`, `composition`, `caption_style`,
    /// `text_preset`, `pack`, `clip_animation`, `filter`).
    #[serde(default)]
    pub kind: Option<ContributionKind>,
    /// Only plugins or contributions whose id, name or tags contain this text.
    #[serde(default)]
    pub query: Option<String>,
}

impl Described for PluginList {
    const SPEC: CommandSpec = reader(
        "plugin.list",
        "List installed plugins and what each contributes (effects, transitions, styles, presets, packs)",
        "PluginList",
    );
}

impl Registrable for PluginList {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<PluginList>().map(drop)
    }
}

/// Whether `text` contains `needle` (already lowercased), ignoring case.
fn has(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(needle)
}

fn contribution_matches(c: &Contribution, needle: &str) -> bool {
    has(c.id.as_str(), needle)
        || c.name.as_deref().is_some_and(|n| has(n, needle))
        || c.tags.iter().any(|t| has(t, needle))
}

impl EngineCommand for PluginList {
    type Context = PluginCtx;
    type Output = PluginListOutput;

    fn run(&self, ctx: &mut PluginCtx) -> Result<PluginListOutput, CmdError> {
        let needle = self
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);
        let mut plugins: Vec<PluginSummary> = Vec::new();
        for p in ctx.registry.plugins() {
            let label = p.label();
            let name = p.manifest().map(|m| m.name.clone());
            let plugin_hit = needle
                .as_deref()
                .is_none_or(|q| has(&label, q) || name.as_deref().is_some_and(|n| has(n, q)));
            let contributions: Vec<ContributionSummary> = p
                .contributions()
                .filter(|c| self.kind.is_none_or(|k| c.kind == k))
                .filter(|c| {
                    plugin_hit
                        || needle
                            .as_deref()
                            .is_some_and(|q| contribution_matches(c, q))
                })
                .map(summary_of)
                .collect();
            if self.kind.is_some() && contributions.is_empty() {
                continue;
            }
            if !plugin_hit && contributions.is_empty() {
                continue;
            }
            plugins.push(PluginSummary {
                id: label,
                name,
                version: p.version().map(ToString::to_string),
                status: p.status(),
                source: Some(p.source()),
                missing: None,
                contributions,
                problems: count(p.problems()),
            });
        }
        plugins.sort_by(|a, b| a.id.cmp(&b.id).then(a.status.cmp(&b.status)));
        if self.kind.is_none() {
            for m in ctx.registry.check_pins(&ctx.pins) {
                let hit = needle.as_deref().is_none_or(|q| {
                    has(&m.plugin, q) || m.name.as_deref().is_some_and(|n| has(n, q))
                });
                if hit {
                    plugins.push(PluginSummary {
                        id: m.plugin,
                        name: m.name,
                        version: Some(m.version),
                        status: PluginStatus::Missing,
                        source: None,
                        missing: Some(m.reason),
                        contributions: Vec::new(),
                        problems: 0,
                    });
                }
            }
        }
        Ok(PluginListOutput {
            host_api: HOST_API.to_owned(),
            plugins,
        })
    }
}

// ----- plugin.describe -----------------------------------------------------------------------

/// Describes a plugin or one contribution. `id` is a plugin id (`cutweave.fx-core`), a
/// contribution id (`cutweave.fx.gaussian-blur`) or a reference (`cutweave.fx.gaussian-blur@1`).
/// Returns the plugin's manifest fields, its contributions with their files, and every load
/// problem with its file, line and column; for a contribution also that contribution. A plugin
/// the open project uses but this installation lacks is described as `missing`.
#[wire]
pub struct PluginDescribe {
    /// A plugin id, a contribution id or a contribution reference (`id@version`).
    pub id: String,
}

impl Described for PluginDescribe {
    const SPEC: CommandSpec = reader(
        "plugin.describe",
        "Describe a plugin or one of its contributions: manifest, files and load problems",
        "PluginDescribe",
    );
}

impl Registrable for PluginDescribe {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<PluginDescribe>().map(drop)
    }
}

impl EngineCommand for PluginDescribe {
    type Context = PluginCtx;
    type Output = PluginDescribeOutput;

    fn run(&self, ctx: &mut PluginCtx) -> Result<PluginDescribeOutput, CmdError> {
        let registry = &ctx.registry;
        let id = self.id.trim();
        if let Ok(reference) = PluginRef::parse(id)
            && let Some(c) = registry.contribution(reference.id())
        {
            if let Some(want) = reference.version()
                && want != c.version.get()
            {
                return Err(CmdError::not_found(
                    ResourceKind::Plugin,
                    format!("{id} (installed: {})", c.reference),
                ));
            }
            let plugin = registry
                .plugin(c.plugin.as_str())
                .ok_or_else(|| CmdError::internal(format!("`{id}` has no plugin")))?;
            return Ok(PluginDescribeOutput {
                plugin: plugin_detail(plugin, &ctx.pins),
                contribution: Some(detail_of(c)),
            });
        }
        let found = registry.plugin(id).or_else(|| {
            // A failed or shadowed folder, by the id its manifest gives or its folder name.
            registry
                .plugins()
                .find(|p| p.raw_id() == Some(id))
                .or_else(|| registry.plugins().find(|p| p.label() == id))
        });
        if let Some(p) = found {
            let mut detail = plugin_detail(p, &ctx.pins);
            if let Some(m) = registry
                .check_pins(ctx.pins.get_key_value(&detail.id))
                .into_iter()
                .next()
            {
                detail.missing = Some(m.reason);
            }
            return Ok(PluginDescribeOutput {
                plugin: detail,
                contribution: None,
            });
        }
        if let Some(m) = registry
            .check_pins(ctx.pins.get_key_value(id))
            .into_iter()
            .next()
        {
            return Ok(PluginDescribeOutput {
                plugin: missing_detail(&m),
                contribution: None,
            });
        }
        Err(CmdError::not_found(ResourceKind::Plugin, id))
    }
}
