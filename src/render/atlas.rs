//! CPU glyph rasterizer + shelf-packed R8 atlas.

use std::collections::HashMap;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use anyhow::{Context, Result};

pub const ATLAS_SIZE: u32 = 2048;
/// Horizontal shift per pixel of height for synthesized italics.
const ITALIC_SLANT: f32 = 0.2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
}

/// Shear a `w`x`h` coverage bitmap so rows above `baseline` (measured in
/// rows from the top) lean right. Returns (bitmap, new width, x offset).
fn shear(buf: &[u8], w: u32, h: u32, baseline: f32, slant: f32) -> (Vec<u8>, u32, i32) {
    let shift = |y: u32| ((baseline - y as f32 - 0.5) * slant).round() as i32;
    let (lo, hi) = (0..h)
        .map(shift)
        .fold((i32::MAX, i32::MIN), |(lo, hi), s| (lo.min(s), hi.max(s)));
    let nw = w + (hi - lo) as u32;
    let mut out = vec![0u8; (nw * h) as usize];
    for y in 0..h {
        let dx = (shift(y) - lo) as u32;
        let src = (y * w) as usize;
        let dst = (y * nw + dx) as usize;
        out[dst..dst + w as usize].copy_from_slice(&buf[src..src + w as usize]);
    }
    (out, nw, lo)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Glyph {
    /// Atlas rect in pixels: x0, y0, x1, y1.
    pub uv: [f32; 4],
    /// Offset of the bitmap's top-left from the cell's top-left.
    pub offset: [f32; 2],
    pub size: [f32; 2],
}

pub struct FontRaster {
    primary: FontVec,
    fallback: Option<FontVec>,
    pub px: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    ascent: f32,
    cache: HashMap<(char, Style), Option<Glyph>>,
    pub pixels: Vec<u8>,
    pub dirty: bool,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
}

fn load(path: &Path) -> Result<FontVec> {
    let data = std::fs::read(path).with_context(|| format!("reading font {}", path.display()))?;
    FontVec::try_from_vec(data).with_context(|| format!("parsing font {}", path.display()))
}

impl FontRaster {
    pub fn new(primary: &Path, fallback: Option<&Path>, px: f32) -> Result<Self> {
        let primary = load(primary)?;
        let fallback = fallback.and_then(|p| match load(p) {
            Ok(f) => Some(f),
            Err(e) => {
                log::warn!("fallback font unavailable: {e:#}");
                None
            }
        });
        let mut r = FontRaster {
            primary,
            fallback,
            px,
            cell_w: 0.0,
            cell_h: 0.0,
            ascent: 0.0,
            cache: HashMap::new(),
            pixels: vec![0; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            dirty: true,
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
        };
        r.set_size(px);
        Ok(r)
    }

    pub fn set_size(&mut self, px: f32) {
        let px = px.clamp(6.0, 200.0);
        self.px = px;
        let scaled = self.primary.as_scaled(PxScale::from(px));
        self.cell_w = scaled
            .h_advance(self.primary.glyph_id('M'))
            .round()
            .max(1.0);
        self.cell_h = (scaled.ascent() - scaled.descent() + scaled.line_gap())
            .round()
            .max(1.0);
        self.ascent = scaled.ascent().round();
        self.clear();
    }

    fn clear(&mut self) {
        self.cache.clear();
        self.pixels.fill(0);
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_h = 0;
        self.dirty = true;
    }

    /// Look up (rasterizing on first use) the glyph for `c`. `None` = blank.
    pub fn glyph(&mut self, c: char, style: Style) -> Option<Glyph> {
        if let Some(g) = self.cache.get(&(c, style)) {
            return *g;
        }
        let g = match self.rasterize(c, style) {
            Ok(g) => g,
            Err(()) => {
                // Atlas full: start over. Glyphs already emitted this frame
                // may be wrong for one frame, which is acceptable.
                log::debug!("glyph atlas full, clearing");
                self.clear();
                self.rasterize(c, style).unwrap_or(None)
            }
        };
        self.cache.insert((c, style), g);
        g
    }

    fn rasterize(&mut self, c: char, style: Style) -> Result<Option<Glyph>, ()> {
        if c == ' ' || c == '\0' {
            return Ok(None);
        }
        let font = if self.primary.glyph_id(c).0 != 0 {
            &self.primary
        } else if let Some(fb) = self.fallback.as_ref().filter(|f| f.glyph_id(c).0 != 0) {
            fb
        } else {
            &self.primary
        };
        let glyph = font
            .glyph_id(c)
            .with_scale_and_position(PxScale::from(self.px), point(0.0, self.ascent));
        let Some(outlined) = font.outline_glyph(glyph) else {
            return Ok(None);
        };
        let b = outlined.px_bounds();
        let w = b.width() as u32;
        let h = b.height() as u32;
        if w == 0 || h == 0 {
            return Ok(None);
        }
        let mut buf = vec![0u8; (w * h) as usize];
        outlined.draw(|x, y, cov| {
            if x < w && y < h {
                buf[(y * w + x) as usize] = (cov.clamp(0.0, 1.0) * 255.0) as u8;
            }
        });
        // Fake bold: smear one pixel to the right.
        let (buf, w) = if style.bold {
            let nw = w + 1;
            let mut out = vec![0u8; (nw * h) as usize];
            for y in 0..h {
                for x in 0..nw {
                    let a = if x < w { buf[(y * w + x) as usize] } else { 0 };
                    let b = if x > 0 {
                        buf[(y * w + x - 1) as usize]
                    } else {
                        0
                    };
                    out[(y * nw + x) as usize] = a.max(b);
                }
            }
            (out, nw)
        } else {
            (buf, w)
        };

        // Fake italic: shear rows around the baseline.
        let mut offset_x = b.min.x;
        let (buf, w) = if style.italic {
            let (out, nw, dx) = shear(&buf, w, h, self.ascent - b.min.y, ITALIC_SLANT);
            offset_x += dx as f32;
            (out, nw)
        } else {
            (buf, w)
        };

        let (ax, ay) = self.alloc(w, h)?;
        for y in 0..h {
            let dst = ((ay + y) * ATLAS_SIZE + ax) as usize;
            let src = (y * w) as usize;
            self.pixels[dst..dst + w as usize].copy_from_slice(&buf[src..src + w as usize]);
        }
        self.dirty = true;
        Ok(Some(Glyph {
            uv: [ax as f32, ay as f32, (ax + w) as f32, (ay + h) as f32],
            offset: [offset_x, b.min.y],
            size: [w as f32, h as f32],
        }))
    }

    fn alloc(&mut self, w: u32, h: u32) -> Result<(u32, u32), ()> {
        const PAD: u32 = 1;
        if w + PAD > ATLAS_SIZE || h + PAD > ATLAS_SIZE {
            return Err(());
        }
        if self.shelf_x + w + PAD > ATLAS_SIZE {
            self.shelf_y += self.shelf_h + PAD;
            self.shelf_x = 0;
            self.shelf_h = 0;
        }
        if self.shelf_y + h + PAD > ATLAS_SIZE {
            return Err(());
        }
        let pos = (self.shelf_x, self.shelf_y);
        self.shelf_x += w + PAD;
        self.shelf_h = self.shelf_h.max(h);
        Ok(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shear_leans_right_above_baseline() {
        // 1px-wide vertical bar, 10 rows, baseline at the bottom.
        let buf = vec![255u8; 10];
        let (out, nw, dx) = shear(&buf, 1, 10, 10.0, 0.2);
        assert_eq!(dx, 0);
        assert_eq!(nw, 3);
        let col = |y: u32| {
            (0..nw)
                .find(|&x| out[(y * nw + x) as usize] == 255)
                .unwrap()
        };
        assert!(col(0) > col(9), "top row should sit right of bottom row");
        assert_eq!(out.iter().filter(|&&v| v == 255).count(), 10);
    }

    #[test]
    fn shear_descender_moves_left() {
        let buf = vec![255u8; 10];
        let (_, _, dx) = shear(&buf, 1, 10, 5.0, 0.2);
        assert!(dx < 0);
    }
}
