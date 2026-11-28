# Plugin manifest v0 (`cutweave-plugin.toml`)

Every plugin is a folder with a `cutweave-plugin.toml` at its top. Manifest v0 is the subset of [research/07 §7](../research/07-plugin-architecture.md#7-packaging-distribution-versioning) that first-party content needs: an id, a version, a licence, the host API it works with, and what it contributes. Implemented in `cutweave-plugins` (WP-3B.01); architecture [§15](../01-architecture.md#15-plugin-system-cutweave-plugins-wit-packagesplugin-sdk). The JSON Schema is generated into [`schema/plugin-manifest.json`](../../schema/plugin-manifest.json), and the schema of each contribution kind's file into [`schema/plugin-contributions.json`](../../schema/plugin-contributions.json) (`cargo xtask gen`; snapshot-tested in `crates/cutweave-plugins/tests/snapshots`).

Phase 6 (WASM host, permissions, signing, distribution) extends this format; it does not replace it. No WASM component, permissions, commands or panels are read yet: a manifest that declares them fails with `unknown field` (or with `host_api` when it asks for a newer host).

## Example

```toml
schema = 1
id = "cutweave.fx-core"
name = "Core effects"
version = "1.0.0"
license = "GPL-3.0-or-later"
host_api = "^0.1"
description = "The built-in blurs, glows and transitions."
authors = ["Cutweave contributors"]
repository = "https://github.com/cutweave/cutweave"

[[contributes.effects]]
id = "cutweave.fx.gaussian-blur"
path = "effects/gaussian-blur/effect.toml"
tags = ["blur", "soft"]

[[contributes.effects]]
id = "cutweave.fx.cross-dissolve"
version = 2
path = "effects/cross-dissolve/effect.toml"
name = "Cross dissolve"
```

## Top-level keys

| Key | Required | Value |
|---|---|---|
| `schema` | yes | The manifest format: `1`. A newer number fails with `unsupported_schema` ("needs a newer Cutweave"). Additive keys keep the format; a breaking change bumps it. |
| `id` | yes | Plugin id: two or more lowercase dot-separated parts of letters, digits, `-` and `_`, reverse-DNS style (`com.example.glitch-pack`), at most 128 characters. First-party plugins use `cutweave.*`. It is also the plugin's namespace in project `custom` data (arch §4.3). |
| `name` | yes | Shown in the app: 1 to 64 characters, no leading or trailing spaces. |
| `version` | yes | A [semantic version](https://semver.org) (`1.2.0`). Projects pin it (see [Pins](#project-pins-and-placeholders)). |
| `license` | yes | An SPDX expression (`GPL-3.0-or-later`, `MIT OR Apache-2.0`). Checked for form, not against the SPDX list. First-party code is `GPL-3.0-or-later`; data may be `CC0-1.0` or `CC-BY-4.0` ([ADR-0011](../adr/0011-licensing.md)). |
| `host_api` | yes | The host API versions the plugin works with, in Cargo's requirement syntax (`^0.1`, `>=0.1, <0.3`). This build provides host API **0.1.0**; a requirement it does not meet fails with `host_api` and the plugin is not loaded. The host API stays `0.x` until the WIT packages of Phase 6 settle. |
| `description` | no | At most 1,000 characters. |
| `authors` | no | Array of strings (`"Name <email>"`). |
| `repository` | no | A URL. |
| `contributes` | no | The contribution tables below. A plugin that contributes nothing loads with an `empty` warning. |

Unknown keys are errors (a typo such as `licence` is reported at its line), at every level.

## Contributions

Each kind is an array of tables, `[[contributes.<table>]]`. Every entry names its own file; the kind's file format belongs to the work package in the last column, and v0 checks only its head (below).

| Table | Kind (`plugin.list`) | Layer | File | Format owner |
|---|---|---|---|---|
| `effects` | `effect` | L1 | `effect.toml` (effects, transitions, generators, blend modes) | WP-4A.01 |
| `compositions` | `composition` | L1.5 | `composition.toml` | WP-3B.05 |
| `caption_styles` | `caption_style` | L0 | `caption-style.toml` | WP-3E.03 |
| `text_presets` | `text_preset` | L0 | `text-preset.json` | WP-3C.05 |
| `packs` | `pack` | L0 | `pack.toml` (stickers, overlays, music, SFX, emoji, fonts, LUTs) | WP-3G.01 |
| `clip_animations` | `clip_animation` | L0 | `clip-anim.toml` | WP-4E.01 |
| `filters` | `filter` | L0 | `filter.toml` | WP-4D.01 |

| Entry key | Required | Value |
|---|---|---|
| `id` | yes | Contribution id, same grammar as a plugin id (`cutweave.fx.gaussian-blur`, `cutweave.cap.bold-pop`). Unique among the contributions of every plugin in use; it need not start with the plugin's id. |
| `version` | no | The contribution's interface version, a positive integer (default `1`). Bump it when a change would break projects that use the contribution (a parameter renamed or removed): projects made with the old version then show a placeholder instead of using the new one wrongly. |
| `path` | yes | The contribution's file, relative to the plugin folder, with `/` between folders; no `.` or `..` parts, `\`, `:` or absolute paths. The file must exist, be inside the folder (also after following links), have the kind's extension (`.json` for text presets, `.toml` for the others) and be at most 4 MiB. |
| `name` | no | Shown in the app; defaults to the file's `name`. |
| `tags` | no | Search tags; default to the file's `tags`. |

### Contribution file heads (L0 validation)

Each contribution file (TOML, or JSON for text presets) is checked against its kind's schema in `schema/plugin-contributions.json`. In v0 the schemas are open: they type the head and allow any other key, which the owning work package specifies and then tightens.

| Key | Kinds | Value |
|---|---|---|
| `id` | all | Optional; when present it must equal the manifest entry's `id` (`id_mismatch`). |
| `name` | all | 1 to 64 characters. |
| `description` | all | At most 1,000 characters. |
| `tags` | all | Array of strings. |
| `kind` | effect | `effect` (default), `transition`, `generator` or `blend`. |
| `kind` | pack | `sticker`, `overlay`, `music`, `sfx`, `emoji`, `font` or `lut`. |
| `slot` | clip animation | `in`, `out` or `combo`. |

`plugin.list` reports an effect's `kind`, a pack's `kind` and a clip animation's `slot` as the contribution's `subkind`.

## Referring to a contribution

A project names a contribution with a **plugin reference**: its id and, after `@`, its version: `"cutweave.fx.gaussian-blur@1"` (`PluginRef`, in `cutweave-model` so the document can hold it). Documents store references with the version. A reference without one (`cutweave.fx.gaussian-blur`) means whatever version is installed; agents may use it in calls, and commands store the resolved version.

Resolution (`ContributionRegistry::resolve`) gives the contribution or a **placeholder** with the reason: `not_installed`, `version_mismatch` (with the installed version) or `wrong_kind` (an effect slot given a caption style). Callers draw or play the placeholder (a passthrough effect, an empty composition) and offer to install.

## Discovery and load rules

- The engine loads two roots, in this order: the **bundled** folder (`plugins/` that ships with Cutweave; `cutweave engine --plugins-dir D`) and the **user's** folder (`--user-plugins-dir D`). Without the flags it loads no plugins. A root that does not exist has no plugins; one that cannot be read is an `io` problem.
- Every subfolder of a root that has a `cutweave-plugin.toml` is a plugin; others (and folders starting with `.`) are skipped. Plugins load by folder name within a root.
- A manifest error keeps the whole plugin out (`failed`). An error in one contribution's entry or file keeps only that contribution out; the plugin is `loaded` with the problem listed.
- A plugin installed twice (same `id` in both roots): the higher version is used and the other is `shadowed` (a warning); a tie goes to the bundled copy.
- A contribution id contributed by two plugins in use: the first in load order keeps it; the other gets `duplicate_contribution` at the entry's line.
- **Hot reload:** `ContributionRegistry::reload(path)` (`EngineHandle::reload_plugins` in the engine) reloads what `path` belongs to: a root (new and removed plugin folders), a plugin folder, or any file inside one. It returns the plugin ids `added`, `updated` and `removed`, and the engine sends `plugin.changed` with them. Readers see consistent snapshots (`SharedRegistry`); a reload never blocks them.

## Diagnostics

Every problem names the file it is in and, where the file says it, the 1-based line and column, compiler style:

```text
plugins/glitch/cutweave-plugin.toml:5:1: error[schema]: unknown field `licence`, expected one of `schema`, `id`, `name`, `version`, `license`, `host_api`, `description`, `authors`, `repository`, `contributes`
```

| Code | Severity | Meaning |
|---|---|---|
| `syntax` | error | Not valid TOML or JSON, or not UTF-8. |
| `schema` | error | A missing or unknown key, a wrong type, a bad id, version, licence, requirement or path. |
| `unsupported_schema` | error | `schema` is newer than this build reads. |
| `host_api` | error | `host_api` does not match this build's host API. |
| `duplicate_contribution` | error | The id is repeated in the manifest or already contributed by another plugin. |
| `path` | error | The path names a folder, has the wrong extension, or leaves the plugin folder through a link. |
| `missing_file` | error | The path names a file that does not exist. |
| `id_mismatch` | error | The contribution file's `id` differs from its entry's. |
| `too_large` | error | The manifest is over 256 KiB or a contribution file over 4 MiB. |
| `io` | error | A file or folder could not be read. |
| `shadowed` | warning | Installed twice; this copy is not used. |
| `empty` | warning | The plugin contributes nothing. |

The engine logs every problem at start; `plugin.describe` returns a plugin's problems as `diagnostics` (`file`, `line`, `column`, `key`, `code`, `severity`, `message`).

## Project pins and placeholders

A project records the plugins it was made with in `Project::plugins`, keyed by plugin id: `{"cutweave.fx-core": {"version": "1.0.0", "name": "Core effects"}}` (`PluginPin`). It is an optional field of project schema v3, left out of the file while empty (R37, arch §17); unknown fields of a pin are kept. The commands that first use a contribution in a project record its plugin's pin (`ContributionRegistry::pin_for`; WP-4A.06 and the other content commands).

A pin is satisfied by the plugin in use with that id at a version compatible with the pinned one (`^pinned`: same major version, or same minor for `0.x`, and not older). A project whose pinned plugin is missing still opens:

- the engine sends `plugin.missing` (one per plugin: `plugin`, the pinned `version`, `name`, `reason` = `not_installed`, `incompatible_version` with `installed`, `failed_to_load` or `invalid_pin`) after `project.opened`;
- `plugin.list` lists the plugin with status `missing` and the reason, and `plugin.describe` describes it;
- references to its contributions resolve to placeholders.

## Queries

Both are read-only engine commands in the MCP catalog (`cutweave_query`; no listed core tool). Full schemas: [commands.md](commands.md).

- `plugin.list{kind?, query?}`: the plugins (installed ones by id, then placeholders for missing ones) with status (`loaded`, `failed`, `shadowed`, `missing`), source (`bundled`, `user`), version, problem count and contributions (`kind`, `id`, `ref`, `name`, `subkind`); plus the build's `host_api`. `kind` keeps only plugins contributing that kind; `query` matches ids, names and tags.
- `plugin.describe{id}`: a plugin id, a contribution id or a reference. The manifest fields, folder, contributions with their files, the project's pin and every diagnostic; for a contribution also that contribution. Unknown: `not_found` (kind `plugin`).
