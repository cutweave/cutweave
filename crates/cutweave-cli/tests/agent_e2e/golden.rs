// SPDX-License-Identifier: GPL-3.0-or-later
//! The rendered-frame golden compare. The agent sees a frame as a JPEG (`render_frame`); the
//! golden is its coarse luma signature, so it survives encoder and rasterizer rounding across
//! operating systems but not a wrong picture (a missing B-roll, a reframe off by a third).
//! [`perturb`] makes the picture a regression would: one cell [`PERTURBATION`] levels off, which
//! the compare must refuse (the rules are in this folder's README).

use serde_json::{Value, json};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// The signature grid: `GRID` x `GRID` mean luma values, row by row.
pub const GRID: usize = 8;
/// The largest difference of one cell (of 255) still counted as the same picture.
pub const TOLERANCE: i32 = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub width: u32,
    pub height: u32,
    pub cells: Vec<u8>,
}

/// The decoded picture: `(width, height, RGB bytes)`.
fn decode(jpeg: &[u8]) -> (usize, usize, Vec<u8>) {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let rgb = decoder.decode().expect("a valid JPEG");
    let info = decoder.info().unwrap();
    (usize::from(info.width), usize::from(info.height), rgb)
}

/// The signature cell of pixel `(x, y)` in a `w` x `h` picture.
fn cell_of(x: usize, y: usize, w: usize, h: usize) -> usize {
    (y * GRID / h) * GRID + x * GRID / w
}

pub fn frame_signature(jpeg: &[u8]) -> Signature {
    let (w, h, rgb) = decode(jpeg);
    let mut sums = vec![(0u64, 0u64); GRID * GRID];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            // Rec. 601 luma in integers.
            let luma = (299 * u64::from(rgb[i])
                + 587 * u64::from(rgb[i + 1])
                + 114 * u64::from(rgb[i + 2]))
                / 1000;
            let cell = cell_of(x, y, w, h);
            sums[cell].0 += luma;
            sums[cell].1 += 1;
        }
    }
    Signature {
        width: u32::try_from(w).unwrap(),
        height: u32::try_from(h).unwrap(),
        cells: sums
            .iter()
            .map(|&(s, n)| u8::try_from(s / n.max(1)).unwrap())
            .collect(),
    }
}

/// How far the perturbed-frame check moves one cell: just past the tolerance, with room for the
/// JPEG round trip, so a picture that changed this much in 1/64th of its area must fail.
pub const PERTURBATION: i32 = TOLERANCE + 6;

/// `jpeg` with signature cell `cell` made `delta` levels of luma brighter (darker when
/// negative), encoded again with the renderer's own JPEG encoder at the quality of agent frames;
/// `delta` 0 is the plain round trip. Every pixel of the cell is blended toward white (or black)
/// by the one fraction that moves the cell's mean luma by `delta`: luma is linear in R, G and B,
/// and a blend never leaves 0..=255, so a saturated colour cannot clip the change away (adding
/// `delta` to each channel would: the colour bars of the test clips sit at 0 and 255).
pub fn perturb(jpeg: &[u8], cell: usize, delta: i32) -> Vec<u8> {
    let (width, height, rgb) = decode(jpeg);
    let in_cell = |pixel: usize| cell_of(pixel % width, pixel / width, width, height) == cell;
    let (mut sum, mut count) = (0.0, 0.0);
    for (pixel, px) in rgb.as_chunks::<3>().0.iter().enumerate() {
        if in_cell(pixel) {
            sum += (299.0 * f64::from(px[0]) + 587.0 * f64::from(px[1]) + 114.0 * f64::from(px[2]))
                / 1000.0;
            count += 1.0;
        }
    }
    let mean = sum / f64::max(count, 1.0);
    // The fraction of the way to white (brighter) or to black (darker).
    let fraction = if delta >= 0 {
        f64::from(delta) / (255.0 - mean).max(1.0)
    } else {
        f64::from(-delta) / mean.max(1.0)
    };
    assert!(
        fraction <= 1.0,
        "cell {cell} (mean {mean:.1}) has no room for {delta}"
    );
    let mut rgba = Vec::with_capacity(width * height * 4);
    for (pixel, px) in rgb.as_chunks::<3>().0.iter().enumerate() {
        let here = in_cell(pixel);
        for &channel in px {
            let value = f64::from(channel);
            let value = match (here, delta >= 0) {
                (false, _) => value,
                (true, true) => value + fraction * (255.0 - value),
                (true, false) => value * (1.0 - fraction),
            };
            // In 0..=255 by construction (a blend between the value and 0 or 255).
            rgba.push(u8::try_from(value.round() as i64).unwrap());
        }
        rgba.push(255);
    }
    let image = cutweave_render::Image {
        width: u32::try_from(width).unwrap(),
        height: u32::try_from(height).unwrap(),
        data: rgba,
    };
    let mut out = Vec::new();
    cutweave_render::encode::encode_jpeg(
        &image,
        cutweave_render::encode::DEFAULT_JPEG_QUALITY,
        &mut out,
    )
    .expect("encode the perturbed frame");
    out
}

/// The cells to perturb, best first, each with its `delta`: the move is *away* from the cell's
/// golden value, so the run's own drift cannot cancel it, and the cells with the most room before
/// white (or black) come first.
pub fn perturbations(frame: &Signature, golden: &[u8]) -> Vec<(usize, i32)> {
    let mut cells: Vec<(usize, i32, i32)> = frame
        .cells
        .iter()
        .zip(golden)
        .enumerate()
        .map(|(i, (&now, &want))| {
            let up = now >= want;
            let room = if up {
                255 - i32::from(now)
            } else {
                i32::from(now)
            };
            (i, room, if up { PERTURBATION } else { -PERTURBATION })
        })
        .collect();
    cells.sort_by_key(|&(i, room, _)| (std::cmp::Reverse(room), i));
    cells
        .into_iter()
        .map(|(cell, _, delta)| (cell, delta))
        .collect()
}

impl Signature {
    pub fn to_json(&self) -> Value {
        json!({ "size": [self.width, self.height], "luma": self.cells })
    }

    /// The luma cells of a golden entry.
    pub fn golden_cells(golden: &Value) -> Vec<u8> {
        let Some(luma) = golden["luma"].as_array() else {
            return Vec::new();
        };
        luma.iter()
            .map(|v| u8::try_from(v.as_u64().unwrap_or(0)).unwrap_or(0))
            .collect()
    }

    /// The largest cell difference to `golden`, or `None` when the picture has another shape.
    pub fn distance(&self, golden: &Value) -> Option<i32> {
        let size = golden["size"].as_array()?;
        if size.first()?.as_u64()? != u64::from(self.width)
            || size.get(1)?.as_u64()? != u64::from(self.height)
        {
            return None;
        }
        let luma = golden["luma"].as_array()?;
        if luma.len() != self.cells.len() {
            return None;
        }
        Some(
            self.cells
                .iter()
                .zip(luma)
                .map(|(&a, b)| (i32::from(a) - i32::try_from(b.as_i64().unwrap()).unwrap()).abs())
                .max()
                .unwrap_or(0),
        )
    }
}

/// [`perturb`]'s promise without an engine: on a picture of saturated colour bars (every channel
/// at 0 or 255, where adding to each channel would clip), the chosen cell's mean luma moves by
/// `delta` within the JPEG round trip's 2 levels, both ways, and no other cell moves further
/// than the round trip does.
#[test]
fn a_perturbation_moves_its_cell_by_delta_even_on_saturated_colours() {
    const BARS: [[u8; 3]; 8] = [
        [255, 255, 255],
        [255, 255, 0],
        [0, 255, 255],
        [0, 255, 0],
        [255, 0, 255],
        [255, 0, 0],
        [0, 0, 255],
        [0, 0, 0],
    ];
    let (w, h) = (256u32, 144u32);
    let mut data = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            data.extend_from_slice(&BARS[(x * 8 / w) as usize]);
            data.push(255);
        }
    }
    let mut jpeg = Vec::new();
    cutweave_render::encode::encode_jpeg(
        &cutweave_render::Image {
            width: w,
            height: h,
            data,
        },
        cutweave_render::encode::DEFAULT_JPEG_QUALITY,
        &mut jpeg,
    )
    .unwrap();
    let original = frame_signature(&jpeg);
    let round_trip = frame_signature(&perturb(&jpeg, 0, 0));
    // Cell 2 is cyan (luma 179), cell 5 red (76): room both ways.
    for (cell, delta) in [
        (2, PERTURBATION),
        (2, -PERTURBATION),
        (5, PERTURBATION),
        (5, -PERTURBATION),
    ] {
        let moved = frame_signature(&perturb(&jpeg, cell, delta));
        let shift = i32::from(moved.cells[cell]) - i32::from(original.cells[cell]);
        assert!(
            (shift - delta).abs() <= 2,
            "cell {cell} by {delta}: moved {shift}"
        );
        for other in (0..GRID * GRID).filter(|&c| c != cell) {
            let off = (i32::from(moved.cells[other]) - i32::from(round_trip.cells[other])).abs();
            assert!(
                off <= 2,
                "cell {other} moved by {off} when cell {cell} was perturbed"
            );
        }
    }
}
