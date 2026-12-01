// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Atlas`]: the pages, the glyph table, the generation threads and the upload bookkeeping.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::fonts::{FontDb, FontId};

use super::pack::Skyline;
use super::store::{Generated, GlyphStore, store_key};
use super::{Params, generate};

/// A glyph of a face at one weight: what [`Atlas::ensure`] is asked for. `font` and `glyph` are
/// [`GlyphPos::font`](crate::layout::GlyphPos::font) and `glyph_id`, so a layout's glyphs map to
/// keys without translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphKey {
    /// The face, in the atlas's [`FontDb`].
    pub font: FontId,
    /// The glyph in that face.
    pub glyph: u16,
    /// The `wght` design of a variable face; 0 keeps the face's default design.
    pub weight: u16,
}

impl GlyphKey {
    /// A key at the face's default design.
    #[must_use]
    pub const fn new(font: FontId, glyph: u16) -> GlyphKey {
        GlyphKey {
            font,
            glyph,
            weight: 0,
        }
    }
}

/// Why a glyph is not an MSDF (the fallback path, WP-3A.06, draws these).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FallbackReason {
    /// A colour glyph (COLR, SVG).
    Colour,
    /// An embedded bitmap (CBDT, sbix).
    Bitmap,
    /// A cell larger than [`AtlasConfig::max_cell`] texels.
    Oversize,
}

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphKind {
    /// A distance field in the atlas: draw it from `uv` and `metrics.plane`.
    Msdf,
    /// Nothing to draw (a space, a glyph without an outline, an unknown face).
    Empty,
    /// Not drawable from the atlas; WP-3A.06 draws it another way.
    Fallback(FallbackReason),
    /// Not generated yet (preview only): draw nothing, or a box, and ask again next frame.
    Placeholder,
}

/// A glyph's geometry.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GlyphMetrics {
    /// The font's advance in em.
    pub advance: f32,
    /// The rectangle the texels cover in em from the pen, `[left, bottom, right, top]`, y up.
    /// It includes the distance-field margin, so draw the whole rectangle.
    pub plane: [f32; 4],
    /// The cell's size in texels at the em size.
    pub size_px: [u32; 2],
}

/// Where a glyph is and what it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphEntry {
    /// What it is.
    pub kind: GlyphKind,
    /// The page (texture array layer) holding the cell.
    pub page: u32,
    /// The cell in the page, normalised, `[u0, v0, u1, v1]`; v grows downward and matches
    /// `metrics.plane`'s top at `v0`.
    pub uv: [f32; 4],
    /// The geometry.
    pub metrics: GlyphMetrics,
}

impl GlyphEntry {
    /// The entry [`Atlas::lookup`] gives for a glyph that is not resident.
    pub const PLACEHOLDER: GlyphEntry = GlyphEntry {
        kind: GlyphKind::Placeholder,
        page: 0,
        uv: [0.0; 4],
        metrics: GlyphMetrics {
            advance: 0.0,
            plane: [0.0; 4],
            size_px: [0, 0],
        },
    };
}

/// Whether the glyphs a frame asked for are all resident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Readiness {
    /// Every glyph is resident.
    Ready,
    /// At least one is still being generated (preview only).
    Pending,
}

/// How [`Atlas::ensure`] treats a glyph that is not resident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Never wait: queue it, answer [`Readiness::Pending`], draw a placeholder.
    Preview,
    /// Wait until it exists. An exported frame is never missing a glyph.
    Export,
}

/// How the atlas is built.
#[derive(Clone)]
pub struct AtlasConfig {
    /// What a texel means.
    pub params: Params,
    /// Page side in texels (square).
    pub page_size: u32,
    /// The most video memory the pages may use, in bytes (RGBA8, so `page_size`² x 4 a page).
    pub vram_budget: u64,
    /// The largest cell, in texels per side, that is still an MSDF; bigger is flagged
    /// [`FallbackReason::Oversize`].
    pub max_cell: u32,
    /// Preview or export.
    pub mode: Mode,
    /// Generation threads (`system` feature). With none, preview generates at most
    /// [`inline_per_ensure`](Self::inline_per_ensure) glyphs per `ensure` call on the calling
    /// thread and export generates them all there.
    pub workers: usize,
    /// How many glyphs one `ensure` generates inline when there are no threads.
    pub inline_per_ensure: usize,
    /// The disk cache, if any.
    pub store: Option<Arc<dyn GlyphStore>>,
}

impl Default for AtlasConfig {
    fn default() -> AtlasConfig {
        AtlasConfig {
            params: Params::default(),
            page_size: 1024,
            vram_budget: 64 * 1024 * 1024,
            max_cell: 96,
            mode: Mode::Preview,
            workers: default_workers(),
            inline_per_ensure: 8,
            store: None,
        }
    }
}

impl std::fmt::Debug for AtlasConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtlasConfig")
            .field("params", &self.params)
            .field("page_size", &self.page_size)
            .field("vram_budget", &self.vram_budget)
            .field("mode", &self.mode)
            .field("workers", &self.workers)
            .field("store", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "system")]
fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8))
}

#[cfg(not(feature = "system"))]
fn default_workers() -> usize {
    0
}

/// The pixel format of the atlas pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// 8 bits per channel, RGBA, **linear** (sample it as `Rgba8Unorm`, never an sRGB format).
    Rgba8Unorm,
}

/// The texture the render pass needs to exist: a 2D array of `layers` pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDesc {
    /// Page width in texels.
    pub width: u32,
    /// Page height in texels.
    pub height: u32,
    /// Number of pages (array layers).
    pub layers: u32,
    /// Format.
    pub format: TextureFormat,
}

/// One rectangle of one page that changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Upload {
    /// The page (array layer).
    pub page: u32,
    /// Left texel.
    pub x: u32,
    /// Top texel.
    pub y: u32,
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// Byte offset of the first texel in [`Atlas::page_bytes`].
    pub offset: usize,
    /// Bytes between rows in [`Atlas::page_bytes`] (the page's row length).
    pub bytes_per_row: usize,
}

/// What changed since the last [`Atlas::take_uploads`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uploads {
    /// The texture that must exist. When it differs from the one the renderer holds (the page
    /// count changed), create the new array first: `uploads` then covers every page in full.
    pub desc: TextureDesc,
    /// The rectangles to write.
    pub uploads: Vec<Upload>,
}

/// Counters, for tests and the stats panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasStats {
    /// Glyphs in the table.
    pub resident: usize,
    /// Pages allocated.
    pub pages: usize,
    /// Glyphs generated from outlines.
    pub generated: u64,
    /// Glyphs read from the disk cache.
    pub disk_hits: u64,
    /// Pages cleared to make room.
    pub evicted_pages: u64,
    /// Glyphs queued and not yet resident.
    pub pending: usize,
}

struct Page {
    pixels: Vec<u8>,
    sky: Skyline,
    glyphs: Vec<GlyphKey>,
    last_used: u64,
}

struct Slot {
    entry: GlyphEntry,
    /// Page index when the cell lives in a page.
    page: Option<usize>,
    last_used: u64,
}

#[derive(Clone)]
struct FaceInfo {
    data: Arc<Vec<u8>>,
    index: u32,
    hash: [u8; 32],
}

#[derive(Default)]
struct Counters {
    generated: AtomicU64,
    disk_hits: AtomicU64,
}

#[derive(Clone)]
struct Job {
    /// Only the generation threads send it back (the `system` feature).
    #[cfg_attr(not(feature = "system"), allow(dead_code))]
    epoch: u64,
    key: GlyphKey,
    face: FaceInfo,
}

#[derive(Clone)]
struct Shared {
    params: Params,
    max_cell: u32,
    store: Option<Arc<dyn GlyphStore>>,
    counters: Arc<Counters>,
}

/// Runs one job: the disk cache first, then the generator, then the disk cache is filled.
fn produce(job: &Job, shared: &Shared) -> Generated {
    let key = store_key(
        &job.face.hash,
        job.key.glyph,
        job.key.weight,
        shared.params,
        shared.max_cell,
    );
    if let Some(store) = &shared.store
        && let Some(g) = store.load(&key).and_then(|b| Generated::decode(&b))
    {
        shared.counters.disk_hits.fetch_add(1, Ordering::Relaxed);
        return g;
    }
    let g = generate(
        &job.face.data,
        job.face.index,
        job.key.glyph,
        job.key.weight,
        shared.params,
        shared.max_cell,
    );
    shared.counters.generated.fetch_add(1, Ordering::Relaxed);
    if let Some(store) = &shared.store {
        store.save(&key, &g.encode());
    }
    g
}

#[cfg(feature = "system")]
struct Pool {
    tx: Option<std::sync::mpsc::Sender<Job>>,
    rx: std::sync::mpsc::Receiver<(u64, GlyphKey, Generated)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

#[cfg(feature = "system")]
impl Pool {
    fn new(n: usize, shared: &Shared) -> Pool {
        use std::sync::Mutex;
        use std::sync::mpsc::channel;
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        let jobs = Arc::new(Mutex::new(jobs));
        let threads = (0..n)
            .filter_map(|i| {
                let jobs = Arc::clone(&jobs);
                let done = done.clone();
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("msdf-{i}"))
                    .spawn(move || {
                        loop {
                            let job = {
                                let Ok(guard) = jobs.lock() else { return };
                                match guard.recv() {
                                    Ok(j) => j,
                                    Err(_) => return,
                                }
                            };
                            // A panic in the generator must not leave `ensure` waiting forever.
                            let g = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                produce(&job, &shared)
                            }))
                            .unwrap_or_else(|_| Generated {
                                kind: GlyphKind::Empty,
                                width: 0,
                                height: 0,
                                plane: [0.0; 4],
                                advance: 0.0,
                                pixels: Vec::new(),
                            });
                            if done.send((job.epoch, job.key, g)).is_err() {
                                return;
                            }
                        }
                    })
                    .ok()
            })
            .collect();
        Pool {
            tx: Some(tx),
            rx,
            threads,
        }
    }
}

#[cfg(feature = "system")]
impl Drop for Pool {
    fn drop(&mut self) {
        self.tx = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// The glyph atlas. See the [module](super) for the model.
pub struct Atlas {
    fonts: FontDb,
    faces: HashMap<FontId, Option<FaceInfo>>,
    cfg: AtlasConfig,
    shared: Shared,
    slots: HashMap<GlyphKey, Slot>,
    pending: BTreeSet<GlyphKey>,
    pages: Vec<Page>,
    max_pages: usize,
    frame: u64,
    epoch: u64,
    uploads: Vec<Upload>,
    synced_layers: u32,
    evicted_pages: u64,
    #[cfg(feature = "system")]
    pool: Option<Pool>,
}

impl std::fmt::Debug for Atlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Atlas")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Atlas {
    /// An atlas over `fonts`.
    #[must_use]
    pub fn new(fonts: FontDb, mut cfg: AtlasConfig) -> Atlas {
        cfg.page_size = cfg.page_size.clamp(64, 8192);
        cfg.max_cell = cfg.max_cell.min(cfg.page_size - 1);
        let page_bytes = u64::from(cfg.page_size) * u64::from(cfg.page_size) * 4;
        let max_pages = usize::try_from((cfg.vram_budget / page_bytes).max(1)).unwrap_or(1);
        let shared = Shared {
            params: cfg.params,
            max_cell: cfg.max_cell,
            store: cfg.store.clone(),
            counters: Arc::new(Counters::default()),
        };
        #[cfg(feature = "system")]
        let pool = (cfg.workers > 0).then(|| Pool::new(cfg.workers, &shared));
        let mut atlas = Atlas {
            fonts,
            faces: HashMap::new(),
            cfg,
            shared,
            slots: HashMap::new(),
            pending: BTreeSet::new(),
            pages: Vec::new(),
            max_pages,
            frame: 0,
            epoch: 0,
            uploads: Vec::new(),
            synced_layers: 0,
            evicted_pages: 0,
            #[cfg(feature = "system")]
            pool,
        };
        atlas.pages.push(atlas.new_page());
        atlas
    }

    fn new_page(&self) -> Page {
        let s = self.cfg.page_size;
        Page {
            pixels: vec![0; s as usize * s as usize * 4],
            sky: Skyline::new(s, s),
            glyphs: Vec::new(),
            last_used: 0,
        }
    }

    /// What a texel means.
    #[must_use]
    pub fn params(&self) -> Params {
        self.cfg.params
    }

    /// The mode in effect.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.cfg.mode
    }

    /// Switches between preview and export (a project's export job sets [`Mode::Export`]).
    pub fn set_mode(&mut self, mode: Mode) {
        self.cfg.mode = mode;
    }

    /// Replaces the font set (the background system-font scan finished, a project font was
    /// added, a project was closed).
    ///
    /// A [`FontId`] is a position in one [`FontDb`] state, so every resident key is **remapped**
    /// through the face's [`FaceKey`](crate::fonts::FaceKey) identity rather than dropped. A
    /// glyph of a face the new set still holds keeps its cell, its pixels and its metrics:
    /// nothing is generated again,
    /// nothing is uploaded again, and the page texture stays valid (the pages and their skylines
    /// are untouched, so [`texture_desc`](Self::texture_desc) does not change either).
    ///
    /// Glyphs of a face the new set does not hold are forgotten; their cells stay occupied until
    /// the page is evicted, exactly as the page-granular eviction leaves a cell. Glyphs still
    /// being generated are dropped, because a worker's answer carries the id it was asked with:
    /// the next [`ensure`](Self::ensure) asks for them again.
    pub fn set_fonts(&mut self, fonts: FontDb) {
        // The faces anything resident or loaded refers to, under the ids of the old set.
        let held: BTreeSet<FontId> = self
            .slots
            .keys()
            .map(|k| k.font)
            .chain(self.faces.keys().copied())
            .collect();
        let moved: HashMap<FontId, FontId> = held
            .into_iter()
            .filter_map(|old| {
                let key = self.fonts.face_key(old)?;
                Some((old, fonts.id_of_key(&key)?))
            })
            .collect();
        self.fonts = fonts;
        // The loaded bytes and their content hash survive, so a surviving face is not read
        // from disk or hashed again either.
        self.faces = std::mem::take(&mut self.faces)
            .into_iter()
            .filter_map(|(old, info)| Some((*moved.get(&old)?, info)))
            .collect();
        self.slots = std::mem::take(&mut self.slots)
            .into_iter()
            .filter_map(|(mut key, slot)| {
                key.font = *moved.get(&key.font)?;
                Some((key, slot))
            })
            .collect();
        for p in &mut self.pages {
            p.glyphs.retain_mut(|key| match moved.get(&key.font) {
                Some(new) => {
                    key.font = *new;
                    true
                }
                None => false,
            });
        }
        self.pending.clear();
        self.epoch += 1;
    }

    /// Starts a frame: glyphs and pages used from here on are safe from eviction until the next
    /// call. Collects finished generation, and trims pages grown past the budget when nothing
    /// in them is in use.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.poll();
        while self.pages.len() > self.max_pages
            && self.pages.last().is_some_and(|p| p.last_used < self.frame)
        {
            let last = self.pages.len() - 1;
            self.drop_page_glyphs(last);
            self.pages.pop();
        }
    }

    /// Declares the glyphs this frame draws. Resident ones are protected from eviction for the
    /// frame; the rest are generated (see [`Mode`]).
    pub fn ensure(&mut self, keys: &[GlyphKey]) -> Readiness {
        let mut keys: Vec<GlyphKey> = keys.to_vec();
        keys.sort_unstable();
        keys.dedup();
        self.touch_resident(&keys);
        self.poll();
        self.touch_resident(&keys);
        let missing: Vec<GlyphKey> = keys
            .iter()
            .copied()
            .filter(|k| !self.slots.contains_key(k) && !self.pending.contains(k))
            .collect();
        self.submit(&missing);
        if self.cfg.mode == Mode::Export {
            self.flush();
            self.touch_resident(&keys);
        }
        if keys.iter().all(|k| self.slots.contains_key(k)) {
            Readiness::Ready
        } else {
            Readiness::Pending
        }
    }

    fn touch_resident(&mut self, keys: &[GlyphKey]) {
        for k in keys {
            if let Some(slot) = self.slots.get_mut(k) {
                slot.last_used = self.frame;
                if let Some(p) = slot.page {
                    self.pages[p].last_used = self.frame;
                }
            }
        }
    }

    /// Blocks until everything queued is resident (what export does; tests use it to settle the
    /// atlas).
    pub fn flush(&mut self) {
        #[cfg(feature = "system")]
        if self.pool.is_some() {
            let mut got: Vec<(GlyphKey, Generated)> = Vec::new();
            while !self.pending.is_empty() {
                let Some(pool) = &self.pool else { break };
                match pool.rx.recv() {
                    Ok((epoch, key, g)) => {
                        if epoch == self.epoch && self.pending.remove(&key) {
                            got.push((key, g));
                        }
                    }
                    Err(_) => break,
                }
            }
            got.sort_by_key(|(k, _)| *k);
            for (k, g) in got {
                self.place(k, &g);
            }
        }
        self.poll();
    }

    /// Takes finished glyphs off the generation threads and packs them (in key order, so one
    /// batch always packs the same way). Returns how many were placed.
    pub fn poll(&mut self) -> usize {
        #[cfg(feature = "system")]
        {
            let mut got: Vec<(GlyphKey, Generated)> = Vec::new();
            if let Some(pool) = &self.pool {
                while let Ok((epoch, key, g)) = pool.rx.try_recv() {
                    if epoch == self.epoch && self.pending.remove(&key) {
                        got.push((key, g));
                    }
                }
            }
            got.sort_by_key(|(k, _)| *k);
            let n = got.len();
            for (k, g) in got {
                self.place(k, &g);
            }
            n
        }
        #[cfg(not(feature = "system"))]
        {
            0
        }
    }

    fn face_info(&mut self, font: FontId) -> Option<FaceInfo> {
        if let Some(f) = self.faces.get(&font) {
            return f.clone();
        }
        let info = self.fonts.data(font).map(|data| {
            let index = self.fonts.face(font).map_or(0, |f| f.record.index);
            let hash = *blake3::hash(&data).as_bytes();
            FaceInfo { data, index, hash }
        });
        self.faces.insert(font, info.clone());
        info
    }

    fn empty(&mut self, key: GlyphKey) {
        let g = Generated {
            kind: GlyphKind::Empty,
            width: 0,
            height: 0,
            plane: [0.0; 4],
            advance: 0.0,
            pixels: Vec::new(),
        };
        self.place(key, &g);
    }

    fn submit(&mut self, missing: &[GlyphKey]) {
        let mut inline_left = if self.cfg.mode == Mode::Export {
            usize::MAX
        } else {
            self.cfg.inline_per_ensure
        };
        for &key in missing {
            let Some(face) = self.face_info(key.font) else {
                self.empty(key);
                continue;
            };
            let job = Job {
                epoch: self.epoch,
                key,
                face,
            };
            #[cfg(feature = "system")]
            if let Some(pool) = &self.pool {
                if let Some(tx) = &pool.tx
                    && tx.send(job).is_ok()
                {
                    self.pending.insert(key);
                }
                continue;
            }
            // No threads: generate here, a few per call in preview.
            if inline_left == 0 {
                continue;
            }
            inline_left -= 1;
            let g = produce(&job, &self.shared);
            self.place(key, &g);
        }
    }

    fn drop_page_glyphs(&mut self, page: usize) {
        let keys = std::mem::take(&mut self.pages[page].glyphs);
        for k in keys {
            self.slots.remove(&k);
        }
    }

    /// Finds room for a `w` x `h` cell: a page with space, a new page under the budget, a
    /// cleared page not used this frame, or (every page in use) a page past the budget.
    fn room(&mut self, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        let (pw, ph) = (w + 1, h + 1);
        for (i, p) in self.pages.iter_mut().enumerate() {
            if let Some((x, y)) = p.sky.pack(pw, ph) {
                return Some((i, x, y));
            }
        }
        if self.pages.len() < self.max_pages {
            self.pages.push(self.new_page());
        } else if let Some(victim) = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.last_used < self.frame)
            .min_by_key(|(i, p)| (p.last_used, *i))
            .map(|(i, _)| i)
        {
            self.drop_page_glyphs(victim);
            self.pages[victim].sky.clear();
            self.pages[victim].last_used = 0;
            self.evicted_pages += 1;
        } else {
            self.pages.push(self.new_page());
        }
        let last = self.pages.len() - 1;
        let target = self
            .pages
            .iter()
            .position(|p| p.sky.used() == 0)
            .unwrap_or(last);
        let (x, y) = self.pages[target].sky.pack(pw, ph)?;
        Some((target, x, y))
    }

    fn place(&mut self, key: GlyphKey, g: &Generated) {
        let mut entry = GlyphEntry {
            kind: g.kind,
            page: 0,
            uv: [0.0; 4],
            metrics: GlyphMetrics {
                advance: g.advance,
                plane: g.plane,
                size_px: [g.width, g.height],
            },
        };
        let mut page = None;
        if g.kind == GlyphKind::Msdf {
            let Some((p, x, y)) = self.room(g.width, g.height) else {
                entry.kind = GlyphKind::Empty;
                self.slots.insert(
                    key,
                    Slot {
                        entry,
                        page: None,
                        last_used: self.frame,
                    },
                );
                return;
            };
            let s = self.cfg.page_size;
            let row = s as usize * 4;
            let w4 = g.width as usize * 4;
            for j in 0..g.height as usize {
                let dst = (y as usize + j) * row + x as usize * 4;
                self.pages[p].pixels[dst..dst + w4]
                    .copy_from_slice(&g.pixels[j * w4..(j + 1) * w4]);
            }
            #[allow(clippy::cast_precision_loss, reason = "texel coordinates under 8192")]
            {
                let sf = s as f32;
                entry.uv = [
                    x as f32 / sf,
                    y as f32 / sf,
                    (x + g.width) as f32 / sf,
                    (y + g.height) as f32 / sf,
                ];
            }
            #[allow(clippy::cast_possible_truncation, reason = "a page index is small")]
            {
                entry.page = p as u32;
            }
            self.pages[p].glyphs.push(key);
            self.pages[p].last_used = self.frame;
            self.uploads.push(Upload {
                page: entry.page,
                x,
                y,
                width: g.width,
                height: g.height,
                offset: y as usize * row + x as usize * 4,
                bytes_per_row: row,
            });
            page = Some(p);
        }
        self.slots.insert(
            key,
            Slot {
                entry,
                page,
                last_used: self.frame,
            },
        );
    }

    /// The entry for `key`: its cell, or [`GlyphEntry::PLACEHOLDER`] when it is not resident
    /// (preview, before the glyph is generated). Never blocks, never copies a page.
    #[must_use]
    pub fn lookup(&self, key: GlyphKey) -> GlyphEntry {
        self.slots
            .get(&key)
            .map_or(GlyphEntry::PLACEHOLDER, |s| s.entry)
    }

    /// The entry for `key` when it is resident.
    #[must_use]
    pub fn entry(&self, key: GlyphKey) -> Option<&GlyphEntry> {
        self.slots.get(&key).map(|s| &s.entry)
    }

    /// The texture the render pass must hold.
    #[must_use]
    pub fn texture_desc(&self) -> TextureDesc {
        TextureDesc {
            width: self.cfg.page_size,
            height: self.cfg.page_size,
            layers: u32::try_from(self.pages.len()).unwrap_or(u32::MAX),
            format: TextureFormat::Rgba8Unorm,
        }
    }

    /// What changed since the last call, to write into the texture. Rectangles are written from
    /// [`page_bytes`](Self::page_bytes) in place (`offset`, `bytes_per_row`): no copy is made.
    pub fn take_uploads(&mut self) -> Uploads {
        let desc = self.texture_desc();
        let uploads = if self.synced_layers == desc.layers {
            std::mem::take(&mut self.uploads)
        } else {
            self.uploads.clear();
            let s = self.cfg.page_size;
            self.pages
                .iter()
                .enumerate()
                .filter(|(_, p)| p.sky.used() > 0)
                .map(|(i, _)| Upload {
                    page: u32::try_from(i).unwrap_or(u32::MAX),
                    x: 0,
                    y: 0,
                    width: s,
                    height: s,
                    offset: 0,
                    bytes_per_row: s as usize * 4,
                })
                .collect()
        };
        self.synced_layers = desc.layers;
        Uploads { desc, uploads }
    }

    /// The whole of page `page` (RGBA8 rows top to bottom), for upload and for tests.
    #[must_use]
    pub fn page_bytes(&self, page: u32) -> &[u8] {
        self.pages.get(page as usize).map_or(&[], |p| &p.pixels)
    }

    /// Counters.
    #[must_use]
    pub fn stats(&self) -> AtlasStats {
        AtlasStats {
            resident: self.slots.len(),
            pages: self.pages.len(),
            generated: self.shared.counters.generated.load(Ordering::Relaxed),
            disk_hits: self.shared.counters.disk_hits.load(Ordering::Relaxed),
            evicted_pages: self.evicted_pages,
            pending: self.pending.len(),
        }
    }
}
