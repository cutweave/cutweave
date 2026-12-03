# Fonts

How Cutweave finds, picks and ships fonts (WP-3A.02; arch [§8](../01-architecture.md), [ADR-0007](../adr/0007-text-rendering.md)). The code is `cutweave_text::fonts`; the commands are `font.list`, `font.get` and `font.import` (catalog commands, see [commands.md](commands.md)).

## Where fonts come from

A face has one of four sources. The order is the priority when two faces match a request equally.

| Source | What | Where it lives |
|---|---|---|
| `project` | Font files the project carries (`assets.fonts`) | Wherever the file is (`path_abs`), or `fonts/` of the project folder (`path_rel`) |
| `bundled` | The OFL set below | `assets/fonts/` (git-ignored; fetched), `fonts/` next to the app when installed, or `CUTWEAVE_FONTS_DIR` |
| `pack` | Downloadable script packs (CJK, Arabic, Devanagari, Thai) | Not available yet: the pack loader is WP-3G.01 |
| `system` | Installed in the operating system | The OS font folders, scanned in the background |

## The bundled set

Fetched, never committed. `cargo xtask fetch-fonts` downloads every file in [`assets/fonts/manifest.toml`](../../assets/fonts/manifest.toml) from its fixed URL (a pinned commit of `github.com/google/fonts`) and checks its SHA-256; run it once per checkout. `cargo xtask fetch-fonts --packs` also fetches the optional pack files (Noto Color Emoji, 25 MB, is one: it is over the installer payload budget on its own).

The committed files are the manifest, `LICENSES.json` (one SPDX `OFL-1.1` entry per family, with the copyright line and source URL) and the four pack descriptions in `assets/fonts/packs/*/pack.toml` (shape only: `items` stays empty until WP-3G.01).

Families: Inter, Roboto, Montserrat, Poppins, Oswald, Bebas Neue, Anton, Playfair Display, Lora, Merriweather, Caveat, Pacifico, Lobster, Bangers, Space Grotesk, JetBrains Mono and Noto Sans (Latin, Cyrillic, Greek). Variable fonts are used where the family has one; Poppins is a few static weights. The installer payload (the `bundled` tier) is 15.5 MB against a budget of 25 MB.

**Licence check.** `cargo xtask check-fonts` (also run by `cargo xtask license-headers --check`, so by `just check`, by `just check-affected` whenever sources change, and by `cargo xtask ci`) fails when a family in the manifest has no `OFL-1.1` entry in `LICENSES.json` (or the entry has no copyright line or source URL), when a licence entry is for a family the manifest does not list, when a font file sits in `assets/fonts/` that the manifest does not list, when a URL is not from `github.com/google/fonts` or `github.com/notofonts`, when a hash is not pinned or does not match a fetched file, and when the bundled payload is over the budget.

## How a request resolves

`FontDb::resolve(family, weight, italic)` is deterministic: it depends only on the faces present, never on the order they were added or on file names.

1. A generic name is replaced: `sans-serif` and `system-ui` by Inter, `serif` by Lora, `monospace` by JetBrains Mono, `cursive` by Caveat, `fantasy` by Bangers.
2. The candidates are the faces whose family name (or alias) equals the request, ignoring case and extra spaces.
3. The best candidate minimises, in order: italic mismatch (oblique counts as italic); distance of the requested weight from the face's weight range (a variable font covers its whole `wght` axis, so distance 0); distance of its width from normal; source priority; then the face's place in the total order (a tie in weight goes to the lighter face).
4. No candidate: the **fallback**. Inter answers (with the requested weight and slant), else Noto Sans, else a sans-serif text face the system installs (Segoe UI, Helvetica Neue, Helvetica, Arial, DejaVu Sans, Liberation Sans, in that order; #405), else the first face in the total order. Without that middle step a machine lacking the bundled set drew every built-in style in whichever installed family sorts first by name (Aharoni Bold on Windows, whose digits stand at x-height). `font.get` says `fallback: true`; `font.list` lists text that names a missing family under `warnings` (`font_fallback`). With no fonts at all there is no answer.

`FontId`s are positions in the total order (source, family, slant, weight, width, PostScript name, path, index): the same on every machine for the same set of fonts, and not stable when fonts are added. Because the order starts with the source, a face only moves when a face is added that sorts before it — one of a higher-priority source, or an earlier one of the same source. Adding **system** fonts, which the background scan does, therefore moves no project, bundled or pack id; adding a **project** font moves every other id.

A `FontId` never leaves the process: no command, project file or cache key carries one. `FaceKey` is the same face's identity without the position (the fields of the total order, which the database already holds, so making one reads no file and hashes nothing); `FontDb::face_key` and `FontDb::id_of_key` are how a cache keyed by `FontId` — the glyph atlas — is carried across a change of the font set instead of being thrown away.

## Fallback chains per script

`FontDb::fallback_chain(script)` returns the face of each family below that exists, in this order (regular weight, upright). Pack families come first, then fonts installed on common systems, then Noto Sans as the last resort. If none exists, the chain is the first face in the database.

| Script | Families |
|---|---|
| Latin | Inter, Noto Sans, Segoe UI, Helvetica Neue, Helvetica, Arial, DejaVu Sans, Liberation Sans |
| Cyrillic, Greek | Noto Sans, Inter, Segoe UI, Helvetica Neue, Helvetica, Arial, DejaVu Sans, Liberation Sans |
| CJK | Noto Sans CJK SC / JP / KR / TC, Microsoft YaHei, Yu Gothic, Malgun Gothic, PingFang SC, Hiragino Sans, Apple SD Gothic Neo, Noto Sans |
| Arabic | Noto Sans Arabic, Noto Naskh Arabic, Segoe UI, Geeza Pro, Noto Sans |
| Devanagari | Noto Sans Devanagari, Nirmala UI, Kohinoor Devanagari, Noto Sans |
| Thai | Noto Sans Thai, Leelawadee UI, Thonburi, Noto Sans |
| Emoji | Noto Color Emoji, Segoe UI Emoji, Apple Color Emoji |

## The system scan and its index

`FontDb::add_dirs` lists the font files of a folder set (path, size, modification time) and parses only the files that differ from the index kept in an `IndexStore`; the editor keeps it in `cache.sqlite` (table `font_index`, schema version 4, `cutweave-cache`). A warm scan costs one directory walk plus decoding the index; a cold one parses every file on several threads. A damaged index, or one from another version, is ignored and rebuilt. `FontCatalog` runs the scan on a background thread and publishes the result; until then `font.list` shows what is known and `scanning: true`.

Measured with 500 synthetic fonts (the OFL test font renamed 500 times) in a debug build: cold about 80 ms, warm about 4 ms (budget: 1.5 s and 100 ms). Real system fonts are larger, so a cold scan of a real machine is slower than the synthetic number.

## Project fonts

`font.import{path}` parses a `.ttf`, `.otf`, `.ttc` or `.otc` file (at most 64 MB), shows its licence (an SPDX id when it is OFL-1.1 or Apache-2.0, else the text it carries) and embedding flags (`fsType`: installable, editable, preview and print, restricted), and adds it to `assets.fonts`, keyed by the BLAKE3 hash of the bytes. The same bytes are one asset. A font whose licence is not recognised, or that restricts embedding, comes back with `notes`; an exported video holds pictures of the text, not the font, but the person importing should confirm the licence.

The file is referenced where it is. `project.collect` and `project.archive` copy project fonts into the copy's `fonts/<hash>.<ext>` and point the copy at them. A font whose file is gone or whose content changed is not an error: it is left out, `font.list` reports `font_missing` or `font_changed`, and text that used its family resolves to the fallback.

The format change is optional data in the unreleased schema v3 (R37): the `assets` object is left out of the file while it is empty, so no fixture changed.
