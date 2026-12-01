// SPDX-License-Identifier: GPL-3.0-or-later
//! The rendered-frame golden compare. The agent sees a frame as a JPEG (`render_frame`); the
//! golden is its coarse luma signature, so it survives encoder and rasterizer rounding across
//! operating systems but not a wrong picture (a missing B-roll, a reframe off by a third).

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

pub fn frame_signature(jpeg: &[u8]) -> Signature {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let rgb = decoder.decode().expect("a valid JPEG");
    let info = decoder.info().unwrap();
    let (w, h) = (usize::from(info.width), usize::from(info.height));
    let mut sums = vec![(0u64, 0u64); GRID * GRID];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            // Rec. 601 luma in integers.
            let luma = (299 * u64::from(rgb[i])
                + 587 * u64::from(rgb[i + 1])
                + 114 * u64::from(rgb[i + 2]))
                / 1000;
            let cell = (y * GRID / h) * GRID + x * GRID / w;
            sums[cell].0 += luma;
            sums[cell].1 += 1;
        }
    }
    Signature {
        width: u32::from(info.width),
        height: u32::from(info.height),
        cells: sums
            .iter()
            .map(|&(s, n)| u8::try_from(s / n.max(1)).unwrap())
            .collect(),
    }
}

impl Signature {
    pub fn to_json(&self) -> Value {
        json!({ "size": [self.width, self.height], "luma": self.cells })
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
