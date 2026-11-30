// SPDX-License-Identifier: GPL-3.0-or-later
//! Skyline rectangle packing (bottom-left): the free space of a page is the area above a
//! "skyline" of columns, and each rectangle goes where it lies lowest, then leftmost.

#[derive(Clone, Copy, Debug)]
struct Node {
    x: u32,
    y: u32,
    w: u32,
}

/// One page's free space.
#[derive(Clone, Debug)]
pub struct Skyline {
    width: u32,
    height: u32,
    nodes: Vec<Node>,
    used: u64,
}

impl Skyline {
    /// An empty page of `width` x `height`.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Skyline {
        Skyline {
            width,
            height,
            nodes: vec![Node {
                x: 0,
                y: 0,
                w: width,
            }],
            used: 0,
        }
    }

    /// Forgets everything placed.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.nodes.push(Node {
            x: 0,
            y: 0,
            w: self.width,
        });
        self.used = 0;
    }

    /// Texels handed out.
    #[must_use]
    pub fn used(&self) -> u64 {
        self.used
    }

    /// The height at which a rectangle of width `w` starting at node `i` rests, if it fits.
    fn rest(&self, i: usize, w: u32, h: u32) -> Option<u32> {
        let x = self.nodes[i].x;
        if x + w > self.width {
            return None;
        }
        let mut y = 0;
        let mut left = w;
        let mut k = i;
        while left > 0 {
            let n = self.nodes.get(k)?;
            y = y.max(n.y);
            if y + h > self.height {
                return None;
            }
            left = left.saturating_sub(n.w);
            k += 1;
        }
        Some(y)
    }

    /// Places a `w` x `h` rectangle and returns its top-left corner.
    pub fn pack(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        let mut best: Option<(u32, u32, usize)> = None; // (top after, x, node)
        for i in 0..self.nodes.len() {
            if let Some(y) = self.rest(i, w, h) {
                let key = (y + h, self.nodes[i].x);
                if best.is_none_or(|(by, bx, _)| key < (by, bx)) {
                    best = Some((key.0, key.1, i));
                }
            }
        }
        let (top, x, i) = best?;
        let y = top - h;
        // Raise the covered columns to the new top.
        let end = x + w;
        let mut out: Vec<Node> = Vec::with_capacity(self.nodes.len() + 1);
        out.extend_from_slice(&self.nodes[..i]);
        out.push(Node { x, y: top, w });
        for n in &self.nodes[i..] {
            let n_end = n.x + n.w;
            if n_end <= end {
                continue;
            }
            let nx = n.x.max(end);
            out.push(Node {
                x: nx,
                y: n.y,
                w: n_end - nx,
            });
        }
        // Merge neighbours of equal height.
        let mut merged: Vec<Node> = Vec::with_capacity(out.len());
        for n in out {
            match merged.last_mut() {
                Some(l) if l.y == n.y => l.w += n.w,
                _ => merged.push(n),
            }
        }
        self.nodes = merged;
        self.used += u64::from(w) * u64::from(h);
        Some((x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_without_overlap() {
        let mut s = Skyline::new(256, 256);
        let mut placed: Vec<(u32, u32, u32, u32)> = Vec::new();
        for i in 0..200u32 {
            let (w, h) = (10 + i % 23, 12 + i % 31);
            let Some((x, y)) = s.pack(w, h) else { break };
            assert!(x + w <= 256 && y + h <= 256);
            for &(px, py, pw, ph) in &placed {
                assert!(
                    x >= px + pw || px >= x + w || y >= py + ph || py >= y + h,
                    "overlap"
                );
            }
            placed.push((x, y, w, h));
        }
        assert!(placed.len() > 40, "packed {}", placed.len());
        let area: u64 = placed.iter().map(|r| u64::from(r.2) * u64::from(r.3)).sum();
        assert_eq!(area, s.used());
    }

    #[test]
    fn full_page_refuses_and_clear_reuses() {
        let mut s = Skyline::new(32, 32);
        assert_eq!(s.pack(32, 32), Some((0, 0)));
        assert_eq!(s.pack(1, 1), None);
        s.clear();
        assert_eq!(s.pack(32, 32), Some((0, 0)));
    }
}
