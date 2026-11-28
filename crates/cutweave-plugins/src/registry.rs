// SPDX-License-Identifier: GPL-3.0-or-later
//! [`ContributionRegistry`]: every plugin folder found under the roots, the contributions of
//! the plugins that loaded, [`PluginRef`] resolution with a [`Placeholder`] for what is not
//! installed, the check of a project's [`PluginPin`]s, and the hot-reload hook
//! [`reload`](ContributionRegistry::reload). [`SharedRegistry`] publishes snapshots for readers
//! that must never block (queries now, the render thread from Phase 4).
//!
//! Rules (manifest v0):
//!
//! - Folders load in root order (bundled first, then the user's), each root's by folder name.
//! - A plugin installed twice (bundled and the user's folder): the higher version is used, a
//!   tie goes to the bundled copy; the other is `shadowed` (a warning).
//! - A manifest error keeps the whole plugin out (`failed`); an error in one contribution's
//!   entry or file keeps only that contribution out.
//! - A contribution id is unique among the plugins in use: the first plugin in load order
//!   keeps it, later ones get a `duplicate_contribution` error for theirs.

use std::{
    collections::BTreeMap,
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use arc_swap::ArcSwap;
use cutweave_commands::wire;
use cutweave_model::{PluginPin, PluginRef};

use crate::{
    diagnostic::{Diagnostic, DiagnosticCode},
    discovery::{Loaded, PluginRoot, PluginSource, load_dir, plugin_dirs},
    ids::{ContributionId, PluginId, PluginVersion, RelPath},
    kinds::ContributionKind,
    manifest::{MANIFEST_FILE, Manifest},
};

/// A contribution of a loaded plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Contribution {
    /// What it is.
    pub kind: ContributionKind,
    /// Its id.
    pub id: ContributionId,
    /// Its interface version (the `@N` of a [`PluginRef`]).
    pub version: NonZeroU32,
    /// The name shown in the app (the manifest entry's, else the file's).
    pub name: Option<String>,
    /// The file's description.
    pub description: Option<String>,
    /// Search tags.
    pub tags: Vec<String>,
    /// The kind's discriminator from its file: an effect's `kind` (`effect`, `transition`,
    /// `generator`, `blend`), a pack's `kind`, a clip animation's `slot`.
    pub subkind: Option<String>,
    /// The plugin that contributes it.
    pub plugin: PluginId,
    /// That plugin's version.
    pub plugin_version: PluginVersion,
    /// Its file as the manifest names it.
    pub path: RelPath,
    /// Its file on disk.
    pub file: PathBuf,
    /// The reference that names it in a project (`id@version`).
    pub reference: PluginRef,
    /// Where its `id` is in the manifest (line, column), for duplicate reports.
    pub(crate) id_at: Option<(u32, u32)>,
}

/// The state of a plugin folder.
#[wire]
#[derive(Copy, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PluginStatus {
    /// In use: its valid contributions are registered.
    Loaded,
    /// Not loaded: the manifest has errors (see its diagnostics).
    Failed,
    /// Installed twice; the other copy is used.
    Shadowed,
    /// Not installed (or not compatible), but the open project uses it: a placeholder.
    Missing,
}

/// A plugin folder and what loading it found.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    dir: PathBuf,
    source: PluginSource,
    root: usize,
    loaded: Loaded,
    status: PluginStatus,
    /// Parallel to `loaded.contributions`: registered (not a duplicate of an earlier one).
    registered: Vec<bool>,
    /// Problems found across plugins (shadowed, duplicate ids).
    derived: Vec<Diagnostic>,
}

impl Plugin {
    fn new(dir: PathBuf, source: PluginSource, root: usize) -> Plugin {
        let loaded = load_dir(&dir);
        Plugin {
            dir,
            source,
            root,
            registered: vec![false; loaded.contributions.len()],
            status: PluginStatus::Failed,
            loaded,
            derived: Vec::new(),
        }
    }

    /// The plugin folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Its manifest file.
    #[must_use]
    pub fn manifest_file(&self) -> PathBuf {
        self.dir.join(MANIFEST_FILE)
    }

    /// Bundled or the user's.
    #[must_use]
    pub fn source(&self) -> PluginSource {
        self.source
    }

    /// Loaded, failed or shadowed.
    #[must_use]
    pub fn status(&self) -> PluginStatus {
        self.status
    }

    /// The manifest, if it is valid.
    #[must_use]
    pub fn manifest(&self) -> Option<&Manifest> {
        self.loaded.manifest.as_ref()
    }

    /// The plugin id, if the manifest is valid.
    #[must_use]
    pub fn id(&self) -> Option<&PluginId> {
        self.manifest().map(|m| &m.id)
    }

    /// The plugin version, if the manifest is valid.
    #[must_use]
    pub fn version(&self) -> Option<&PluginVersion> {
        self.manifest().map(|m| &m.version)
    }

    /// What to call it: the id, else the id the manifest text gives, else the folder name.
    #[must_use]
    pub fn label(&self) -> String {
        if let Some(id) = self.id() {
            return id.to_string();
        }
        if let Some(id) = &self.loaded.raw_id {
            return id.clone();
        }
        self.dir.file_name().map_or_else(
            || self.dir.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// Its registered contributions, in manifest order (none unless it is loaded).
    pub fn contributions(&self) -> impl Iterator<Item = &Contribution> {
        self.loaded
            .contributions
            .iter()
            .zip(&self.registered)
            .filter(|(_, registered)| **registered)
            .map(|(c, _)| c)
    }

    /// Every problem: the manifest's and its files', then those found across plugins.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.loaded.diagnostics.iter().chain(&self.derived)
    }

    /// How many problems it has.
    #[must_use]
    pub fn problems(&self) -> usize {
        self.loaded.diagnostics.len() + self.derived.len()
    }

    /// The id the manifest text gives, even when the manifest is invalid.
    pub(crate) fn raw_id(&self) -> Option<&str> {
        self.id()
            .map(PluginId::as_str)
            .or(self.loaded.raw_id.as_deref())
    }
}

/// What a [`PluginRef`] resolves to.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolution<'a> {
    /// The contribution.
    Found(&'a Contribution),
    /// Nothing usable: draw or play a placeholder (a passthrough effect, an empty
    /// composition) and offer to install.
    Placeholder(Placeholder),
}

impl<'a> Resolution<'a> {
    /// The contribution, if found.
    #[must_use]
    pub fn found(&self) -> Option<&'a Contribution> {
        match self {
            Resolution::Found(c) => Some(c),
            Resolution::Placeholder(_) => None,
        }
    }
}

/// Stands in for a contribution a project references but this installation cannot provide.
#[wire]
#[non_exhaustive]
pub struct Placeholder {
    /// The reference as the project has it.
    #[serde(rename = "ref")]
    pub reference: PluginRef,
    /// The kind the caller asked for, if it asked for one.
    #[serde(default)]
    pub kind: Option<ContributionKind>,
    /// Why there is nothing to use.
    pub reason: PlaceholderReason,
}

/// Why a reference resolves to a placeholder.
#[wire]
#[serde(tag = "code", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlaceholderReason {
    /// No installed plugin contributes this id.
    NotInstalled,
    /// It is installed in another interface version.
    VersionMismatch {
        /// The version installed.
        installed: u32,
    },
    /// The id belongs to a contribution of another kind.
    WrongKind {
        /// The kind it is.
        found: ContributionKind,
    },
}

/// A plugin the open project pins that this installation cannot provide.
#[wire]
#[non_exhaustive]
pub struct MissingPlugin {
    /// The plugin id, as pinned.
    pub plugin: String,
    /// The pinned version.
    pub version: String,
    /// The plugin's name when it was pinned.
    #[serde(default)]
    pub name: Option<String>,
    /// Why it is missing.
    pub reason: MissingReason,
    /// The version installed, when an incompatible one is.
    #[serde(default)]
    pub installed: Option<String>,
}

/// Why a pinned plugin is missing.
#[wire]
#[derive(Copy, Eq, Hash)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MissingReason {
    /// Not installed.
    NotInstalled,
    /// Installed, but in a version that does not satisfy the pin (`^pinned`).
    IncompatibleVersion,
    /// Installed, but its manifest has errors.
    FailedToLoad,
    /// The pin itself is not a valid plugin id and version.
    InvalidPin,
}

/// What a reload changed: plugin ids, sorted (the payload of `plugin.changed`).
#[wire]
#[derive(Default, Eq)]
#[non_exhaustive]
pub struct PluginChange {
    /// Plugins now in use that were not before.
    pub added: Vec<String>,
    /// Plugins in use before and after whose manifest or contributions changed.
    pub updated: Vec<String>,
    /// Plugins no longer in use.
    pub removed: Vec<String>,
}

impl PluginChange {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

/// What a plugin in use looks like, for comparing before and after a reload.
type Fingerprint = BTreeMap<PluginId, (Option<Manifest>, PathBuf, Vec<Contribution>)>;

/// The plugins found under the plugin roots and their contributions.
///
/// Cheap to read; [`reload`](Self::reload) rescans one plugin folder or one root. Share it
/// between threads through [`SharedRegistry`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContributionRegistry {
    roots: Vec<PluginRoot>,
    /// Every plugin folder, in load order.
    plugins: Vec<Plugin>,
    /// The plugin in use per id.
    active: BTreeMap<PluginId, usize>,
    /// The registered contributions: (plugin, index in its contributions).
    index: BTreeMap<ContributionId, (usize, usize)>,
    /// Roots that could not be read, by root index.
    root_problems: Vec<(usize, Diagnostic)>,
}

impl ContributionRegistry {
    /// An empty registry (no roots).
    #[must_use]
    pub fn new() -> ContributionRegistry {
        ContributionRegistry::default()
    }

    /// Discovers and loads the plugins under `roots`, in that order.
    #[must_use]
    pub fn load(roots: impl IntoIterator<Item = PluginRoot>) -> ContributionRegistry {
        let mut registry = ContributionRegistry {
            roots: roots.into_iter().collect(),
            ..ContributionRegistry::default()
        };
        for root in 0..registry.roots.len() {
            registry.scan_root(root);
        }
        registry.rebuild();
        registry
    }

    /// The plugin roots.
    #[must_use]
    pub fn roots(&self) -> &[PluginRoot] {
        &self.roots
    }

    /// Every plugin folder found, in load order (loaded, failed and shadowed ones).
    pub fn plugins(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter()
    }

    /// The plugin in use with id `id`.
    #[must_use]
    pub fn plugin(&self, id: &str) -> Option<&Plugin> {
        let id = PluginId::parse(id).ok()?;
        self.active.get(&id).map(|&i| &self.plugins[i])
    }

    /// The registered contribution `id`.
    #[must_use]
    pub fn contribution(&self, id: &str) -> Option<&Contribution> {
        let id = ContributionId::parse(id).ok()?;
        self.index
            .get(&id)
            .map(|&(p, c)| &self.plugins[p].loaded.contributions[c])
    }

    /// The registered contributions (of `kind`, or all), by id.
    pub fn contributions(
        &self,
        kind: Option<ContributionKind>,
    ) -> impl Iterator<Item = &Contribution> {
        self.index
            .values()
            .map(|&(p, c)| &self.plugins[p].loaded.contributions[c])
            .filter(move |c| kind.is_none_or(|k| c.kind == k))
    }

    /// Every problem: unreadable roots, then each plugin's in load order.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.root_problems
            .iter()
            .map(|(_, d)| d)
            .chain(self.plugins.iter().flat_map(Plugin::diagnostics))
    }

    /// Resolves `reference` to a registered contribution, or a placeholder saying why there
    /// is none.
    #[must_use]
    pub fn resolve(&self, reference: &PluginRef) -> Resolution<'_> {
        self.resolve_inner(reference, None)
    }

    /// [`resolve`](Self::resolve), also requiring the contribution to be of `kind` (an effect
    /// slot must not get a caption style).
    #[must_use]
    pub fn resolve_kind(&self, kind: ContributionKind, reference: &PluginRef) -> Resolution<'_> {
        self.resolve_inner(reference, Some(kind))
    }

    fn resolve_inner(
        &self,
        reference: &PluginRef,
        kind: Option<ContributionKind>,
    ) -> Resolution<'_> {
        let placeholder = |reason| {
            Resolution::Placeholder(Placeholder {
                reference: reference.clone(),
                kind,
                reason,
            })
        };
        let Some(found) = self.contribution(reference.id()) else {
            return placeholder(PlaceholderReason::NotInstalled);
        };
        if let Some(want) = reference.version()
            && want != found.version.get()
        {
            return placeholder(PlaceholderReason::VersionMismatch {
                installed: found.version.get(),
            });
        }
        if let Some(want) = kind
            && want != found.kind
        {
            return placeholder(PlaceholderReason::WrongKind { found: found.kind });
        }
        Resolution::Found(found)
    }

    /// The pins of a project (`Project::plugins`) that this installation cannot satisfy, in
    /// pin order. A pin is satisfied by the plugin in use with that id at a version
    /// compatible with the pinned one (`^pinned`).
    pub fn check_pins<'p>(
        &self,
        pins: impl IntoIterator<Item = (&'p String, &'p PluginPin)>,
    ) -> Vec<MissingPlugin> {
        let mut out = Vec::new();
        for (id, pin) in pins {
            let missing = |reason, installed: Option<&PluginVersion>| MissingPlugin {
                plugin: id.clone(),
                version: pin.version.clone(),
                name: pin.name.clone(),
                reason,
                installed: installed.map(ToString::to_string),
            };
            let (Ok(_), Ok(pinned)) = (PluginId::parse(id), semver::Version::parse(&pin.version))
            else {
                out.push(missing(MissingReason::InvalidPin, None));
                continue;
            };
            match self.plugin(id) {
                Some(p) => {
                    if let Some(version) = p.version()
                        && !version.satisfies_pin(&pinned)
                    {
                        out.push(missing(MissingReason::IncompatibleVersion, Some(version)));
                    }
                }
                None if self.plugins.iter().any(|p| p.raw_id() == Some(id.as_str())) => {
                    out.push(missing(MissingReason::FailedToLoad, None));
                }
                None => out.push(missing(MissingReason::NotInstalled, None)),
            }
        }
        out
    }

    /// The pin a project records when a command first uses `contribution`: its plugin's id,
    /// version and name.
    #[must_use]
    pub fn pin_for(&self, contribution: &Contribution) -> (String, PluginPin) {
        let name = self
            .plugin(contribution.plugin.as_str())
            .and_then(Plugin::manifest)
            .map(|m| m.name.clone());
        (
            contribution.plugin.to_string(),
            PluginPin::new(contribution.plugin_version.as_str(), name),
        )
    }

    /// The hot-reload hook: reloads what `path` belongs to and returns what changed.
    ///
    /// `path` may be a plugin root (rescans it: new and removed plugin folders), a plugin
    /// folder, or any file or folder inside one (its manifest, a contribution file): that
    /// plugin folder is reloaded, or dropped if it is gone or has no manifest any more. A
    /// path outside every root changes nothing.
    pub fn reload(&mut self, path: &Path) -> PluginChange {
        let before = self.fingerprint();
        let target = normalize(path);
        let mut handled = false;
        for root in 0..self.roots.len() {
            let root_path = normalize(&self.roots[root].path);
            if target == root_path {
                self.scan_root(root);
                handled = true;
                break;
            }
            if let Ok(rest) = target.strip_prefix(&root_path)
                && let Some(first) = rest.components().next()
            {
                let dir = self.roots[root].path.join(first.as_os_str());
                self.reload_dir(root, &dir);
                handled = true;
                break;
            }
        }
        if !handled {
            tracing::debug!(path = %path.display(), "plugin reload: not under a plugin root");
            return PluginChange::default();
        }
        self.rebuild();
        diff(&before, &self.fingerprint())
    }

    /// Rescans every root.
    pub fn reload_all(&mut self) -> PluginChange {
        let before = self.fingerprint();
        for root in 0..self.roots.len() {
            self.scan_root(root);
        }
        self.rebuild();
        diff(&before, &self.fingerprint())
    }

    /// Replaces root `root`'s plugin folders with a fresh scan of it.
    fn scan_root(&mut self, root: usize) {
        self.plugins.retain(|p| p.root != root);
        self.root_problems.retain(|(r, _)| *r != root);
        let source = self.roots[root].source;
        let dirs = match plugin_dirs(&self.roots[root]) {
            Ok(dirs) => dirs,
            Err(d) => {
                self.root_problems.push((root, d));
                Vec::new()
            }
        };
        let at = self.plugins.iter().take_while(|p| p.root < root).count();
        let fresh: Vec<Plugin> = dirs
            .into_iter()
            .map(|dir| Plugin::new(dir, source, root))
            .collect();
        self.plugins.splice(at..at, fresh);
    }

    /// Reloads (or drops) the plugin folder `dir` of root `root`.
    fn reload_dir(&mut self, root: usize, dir: &Path) {
        let name = dir.file_name().map(std::ffi::OsStr::to_os_string);
        self.plugins
            .retain(|p| !(p.root == root && p.dir.file_name() == name.as_deref()));
        let hidden = name
            .as_deref()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if hidden || !dir.is_dir() || !dir.join(MANIFEST_FILE).is_file() {
            return;
        }
        let plugin = Plugin::new(dir.to_path_buf(), self.roots[root].source, root);
        let at = self
            .plugins
            .iter()
            .take_while(|p| {
                p.root < root || (p.root == root && p.dir.file_name() < name.as_deref())
            })
            .count();
        self.plugins.insert(at, plugin);
    }

    /// Recomputes which plugins are in use and which contributions are registered.
    fn rebuild(&mut self) {
        self.active.clear();
        self.index.clear();
        for p in &mut self.plugins {
            p.derived.clear();
            p.registered = vec![false; p.loaded.contributions.len()];
            p.status = if p.loaded.manifest.is_some() {
                PluginStatus::Loaded
            } else {
                PluginStatus::Failed
            };
        }
        // One copy per plugin id: the highest version; a tie keeps the earlier (bundled).
        for i in 0..self.plugins.len() {
            let Some(id) = self.plugins[i].id().cloned() else {
                continue;
            };
            let Some(&j) = self.active.get(&id) else {
                self.active.insert(id, i);
                continue;
            };
            let (keep, drop) = if self.plugins[i].version() > self.plugins[j].version() {
                (i, j)
            } else {
                (j, i)
            };
            self.active.insert(id, keep);
            let used = format!(
                "this copy is not used: version {} in {} is",
                self.plugins[keep]
                    .version()
                    .map_or_else(String::new, ToString::to_string),
                self.plugins[keep].dir.display()
            );
            let file = self.plugins[drop].manifest_file();
            let shadowed = &mut self.plugins[drop];
            shadowed.status = PluginStatus::Shadowed;
            shadowed
                .derived
                .push(Diagnostic::warning(DiagnosticCode::Shadowed, &file, used));
        }
        // Contributions, in load order: the first plugin keeps an id.
        for i in 0..self.plugins.len() {
            if self.plugins[i].status != PluginStatus::Loaded {
                continue;
            }
            for c in 0..self.plugins[i].loaded.contributions.len() {
                let id = self.plugins[i].loaded.contributions[c].id.clone();
                if let Some(&(owner, _)) = self.index.get(&id) {
                    let message = format!(
                        "`{id}` is already contributed by plugin `{}` ({}); every contribution \
                         needs an id of its own",
                        self.plugins[owner].label(),
                        self.plugins[owner].dir.display()
                    );
                    let file = self.plugins[i].manifest_file();
                    let mut d =
                        Diagnostic::error(DiagnosticCode::DuplicateContribution, &file, message);
                    if let Some((line, column)) = self.plugins[i].loaded.contributions[c].id_at {
                        d = d.at(line, column);
                    }
                    self.plugins[i].derived.push(d);
                } else {
                    self.index.insert(id, (i, c));
                    self.plugins[i].registered[c] = true;
                }
            }
        }
    }

    fn fingerprint(&self) -> Fingerprint {
        self.active
            .iter()
            .map(|(id, &i)| {
                let p = &self.plugins[i];
                (
                    id.clone(),
                    (
                        p.loaded.manifest.clone(),
                        p.dir.clone(),
                        p.contributions().cloned().collect(),
                    ),
                )
            })
            .collect()
    }
}

fn diff(before: &Fingerprint, after: &Fingerprint) -> PluginChange {
    let mut change = PluginChange::default();
    for (id, now) in after {
        match before.get(id) {
            None => change.added.push(id.to_string()),
            Some(was) if was != now => change.updated.push(id.to_string()),
            Some(_) => {}
        }
    }
    change.removed = before
        .keys()
        .filter(|id| !after.contains_key(*id))
        .map(ToString::to_string)
        .collect();
    change
}

/// `path` with links and `..` resolved, as far as it exists (a deleted plugin folder still
/// maps to its root).
fn normalize(path: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            normalize(parent).join(name)
        }
        _ => path.to_path_buf(),
    }
}

/// A [`ContributionRegistry`] shared between threads: readers take a snapshot without
/// locking ([`snapshot`](Self::snapshot)); reloads are serialized and publish a new snapshot.
#[derive(Debug)]
pub struct SharedRegistry {
    current: ArcSwap<ContributionRegistry>,
    writer: Mutex<()>,
}

impl Default for SharedRegistry {
    fn default() -> SharedRegistry {
        SharedRegistry::new(ContributionRegistry::new())
    }
}

impl SharedRegistry {
    /// Shares `registry`.
    #[must_use]
    pub fn new(registry: ContributionRegistry) -> SharedRegistry {
        SharedRegistry {
            current: ArcSwap::from_pointee(registry),
            writer: Mutex::new(()),
        }
    }

    /// The registry as it is now. Never blocks.
    #[must_use]
    pub fn snapshot(&self) -> Arc<ContributionRegistry> {
        self.current.load_full()
    }

    /// [`ContributionRegistry::reload`] on a copy, then publishes it.
    pub fn reload(&self, path: &Path) -> PluginChange {
        self.update(|r| r.reload(path))
    }

    /// [`ContributionRegistry::reload_all`] on a copy, then publishes it.
    pub fn reload_all(&self) -> PluginChange {
        self.update(ContributionRegistry::reload_all)
    }

    fn update(&self, f: impl FnOnce(&mut ContributionRegistry) -> PluginChange) -> PluginChange {
        let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = ContributionRegistry::clone(&self.current.load());
        let change = f(&mut next);
        self.current.store(Arc::new(next));
        change
    }
}
