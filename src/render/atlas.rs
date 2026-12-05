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
    fallbacks: Vec<FontVec>,
    pub px: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    ascent: f32,
    /// Keyed by (char, style, pixel size, text-mode rows) so several text
    /// sizes and modes share one atlas.
    cache: HashMap<(char, Style, u16, u8), Option<Glyph>>,
    /// Text mode: terminal glyphs are drawn with this many pixel rows and
    /// scaled up blocky. None draws them at full resolution.
    text_rows: Option<u32>,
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
    pub fn new(primary: &Path, fallbacks: &[std::path::PathBuf], px: f32) -> Result<Self> {
        let primary = load(primary)?;
        let fallbacks = fallbacks
            .iter()
            .filter_map(|p| match load(p) {
                Ok(f) => Some(f),
                Err(e) => {
                    log::warn!("fallback font unavailable: {e:#}");
                    None
                }
            })
            .collect();
        let mut r = FontRaster {
            primary,
            fallbacks,
            px,
            cell_w: 0.0,
            cell_h: 0.0,
            ascent: 0.0,
            cache: HashMap::new(),
            text_rows: None,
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
        let (cw, ch, ascent) = self.metrics(px);
        self.cell_w = cw;
        self.cell_h = ch;
        self.ascent = ascent;
        self.clear();
    }

    /// Cell width, cell height and baseline for text at `px`.
    pub fn metrics(&self, px: f32) -> (f32, f32, f32) {
        let scaled = self.primary.as_scaled(PxScale::from(px));
        let cw = scaled
            .h_advance(self.primary.glyph_id('M'))
            .round()
            .max(1.0);
        let ch = (scaled.ascent() - scaled.descent() + scaled.line_gap())
            .round()
            .max(1.0);
        (cw, ch, scaled.ascent().round())
    }

    fn clear(&mut self) {
        self.cache.clear();
        self.pixels.fill(0);
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_h = 0;
        self.dirty = true;
    }

    pub fn text_rows(&self) -> Option<u32> {
        self.text_rows
    }

    /// Switch text mode (pixel rows per character, or None for native).
    pub fn set_text_rows(&mut self, rows: Option<u32>) {
        if rows != self.text_rows {
            self.text_rows = rows;
            self.clear();
        }
    }

    /// Look up (rasterizing on first use) the glyph for `c` at the
    /// terminal's text size, in the current text mode. `None` = blank.
    pub fn glyph(&mut self, c: char, style: Style) -> Option<Glyph> {
        self.cached(c, style, self.px, self.text_rows)
    }

    /// Like [`glyph`](Self::glyph) but at an arbitrary pixel size and always
    /// at full resolution (for the menu).
    pub fn glyph_px(&mut self, c: char, style: Style, px: f32) -> Option<Glyph> {
        self.cached(c, style, px, None)
    }

    fn cached(&mut self, c: char, style: Style, px: f32, rows: Option<u32>) -> Option<Glyph> {
        let key = (c, style, px.round() as u16, rows.unwrap_or(0) as u8);
        if let Some(g) = self.cache.get(&key) {
            return *g;
        }
        let raster = |r: &mut Self| match rows {
            Some(n) => r.rasterize_text_mode(c, style, px, n),
            None => r.rasterize(c, style, px),
        };
        let g = match raster(self) {
            Ok(g) => g,
            Err(()) => {
                // Atlas full: start over. Glyphs already emitted this frame
                // may be wrong for one frame, which is acceptable.
                log::debug!("glyph atlas full, clearing");
                self.clear();
                raster(self).unwrap_or(None)
            }
        };
        self.cache.insert(key, g);
        g
    }

    /// The first font that has `c`.
    fn font_for(&self, c: char) -> Option<&FontVec> {
        let has = |f: &FontVec| f.glyph_id(c).0 != 0;
        if has(&self.primary) {
            Some(&self.primary)
        } else {
            self.fallbacks.iter().find(|f| has(f))
        }
    }

    /// A text-mode glyph: drawn into a cell `rows` pixels tall, with hard
    /// on/off pixels like a character ROM, then scaled up blocky to fill
    /// the real cell. Returned as a whole cell.
    fn rasterize_text_mode(
        &mut self,
        c: char,
        style: Style,
        px: f32,
        rows: u32,
    ) -> Result<Option<Glyph>, ()> {
        if c == ' ' || c == '\0' {
            return Ok(None);
        }
        let (cell_w, cell_h, _) = self.metrics(px);
        let (cw, ch) = (cell_w as u32, cell_h as u32);
        // Block and braille characters are crisp already.
        if builtin_glyph(c, 1, 1).is_some() {
            return self.rasterize(c, style, px);
        }
        let low_px = px * rows as f32 / cell_h;
        let (lcw, _, lasc) = self.metrics(low_px);
        let (lw, lh) = (lcw as u32, rows);
        let Some(font) = self.font_for(c) else {
            return Ok(None);
        };
        let glyph = font
            .glyph_id(c)
            .with_scale_and_position(PxScale::from(low_px), point(0.0, lasc));
        let Some(outlined) = font.outline_glyph(glyph) else {
            return Ok(None);
        };
        let b = outlined.px_bounds();
        let mut low = vec![false; (lw * lh) as usize];
        outlined.draw(|x, y, cov| {
            let (cx, cy) = (x as i32 + b.min.x as i32, y as i32 + b.min.y as i32);
            if cov >= 0.4 && cx >= 0 && cy >= 0 && (cx as u32) < lw && (cy as u32) < lh {
                low[(cy as u32 * lw + cx as u32) as usize] = true;
            }
        });
        if style.bold {
            // Character-ROM bold: every pixel doubled one to the right.
            for y in 0..lh {
                for x in (1..lw).rev() {
                    let i = (y * lw + x) as usize;
                    low[i] = low[i] || low[i - 1];
                }
            }
        }
        if !low.iter().any(|&p| p) {
            return Ok(None);
        }
        let buf = upscale(&low, lw, lh, cw, ch);
        let (ax, ay) = self.alloc(cw, ch)?;
        self.blit(ax, ay, &buf, cw, ch);
        Ok(Some(Glyph {
            uv: [ax as f32, ay as f32, (ax + cw) as f32, (ay + ch) as f32],
            offset: [0.0, 0.0],
            size: [cw as f32, ch as f32],
        }))
    }

    fn rasterize(&mut self, c: char, style: Style, px: f32) -> Result<Option<Glyph>, ()> {
        if c == ' ' || c == '\0' {
            return Ok(None);
        }
        // Graph/meter characters are drawn procedurally so they tile
        // seamlessly and never depend on font coverage.
        let (cell_w, cell_h, ascent) = self.metrics(px);
        let (cw, ch) = (cell_w as u32, cell_h as u32);
        if let Some(buf) = builtin_glyph(c, cw, ch) {
            let (ax, ay) = self.alloc(cw, ch)?;
            self.blit(ax, ay, &buf, cw, ch);
            return Ok(Some(Glyph {
                uv: [ax as f32, ay as f32, (ax + cw) as f32, (ay + ch) as f32],
                offset: [0.0, 0.0],
                size: [cw as f32, ch as f32],
            }));
        }

        let font = if let Some(f) = self.font_for(c) {
            f
        } else {
            // No font has it: leave the cell blank rather than drawing the
            // primary font's "missing glyph" (a '?' in the VGA fonts).
            log::debug!("no font covers U+{:04X}", c as u32);
            return Ok(None);
        };
        let glyph = font
            .glyph_id(c)
            .with_scale_and_position(PxScale::from(px), point(0.0, ascent));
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
            let (out, nw, dx) = shear(&buf, w, h, ascent - b.min.y, ITALIC_SLANT);
            offset_x += dx as f32;
            (out, nw)
        } else {
            (buf, w)
        };

        let (ax, ay) = self.alloc(w, h)?;
        self.blit(ax, ay, &buf, w, h);
        Ok(Some(Glyph {
            uv: [ax as f32, ay as f32, (ax + w) as f32, (ay + h) as f32],
            offset: [offset_x, b.min.y],
            size: [w as f32, h as f32],
        }))
    }

    fn blit(&mut self, ax: u32, ay: u32, buf: &[u8], w: u32, h: u32) {
        for y in 0..h {
            let dst = ((ay + y) * ATLAS_SIZE + ax) as usize;
            let src = (y * w) as usize;
            self.pixels[dst..dst + w as usize].copy_from_slice(&buf[src..src + w as usize]);
        }
        self.dirty = true;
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

/// Nearest-neighbor scale of an on/off `lw`x`lh` bitmap to `w`x`h` coverage.
fn upscale(low: &[bool], lw: u32, lh: u32, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h) as usize];
    for y in 0..h {
        let sy = (y * lh / h).min(lh - 1);
        for x in 0..w {
            let sx = (x * lw / w).min(lw - 1);
            if low[(sy * lw + sx) as usize] {
                out[(y * w + x) as usize] = 255;
            }
        }
    }
    out
}

/// Cell-sized bitmaps for braille patterns (U+2800–U+28FF) and block
/// elements (U+2580–U+259F, except the ░▒▓ shades, which the font draws).
fn builtin_glyph(c: char, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; (w * h) as usize];
    // Fill the fractional rectangle [x0,x1) x [y0,y1) of the cell.
    let mut fill = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (px0, px1) = (
            (x0 * w as f32).round() as u32,
            (x1 * w as f32).round() as u32,
        );
        let (py0, py1) = (
            (y0 * h as f32).round() as u32,
            (y1 * h as f32).round() as u32,
        );
        for y in py0..py1.min(h) {
            for x in px0..px1.min(w) {
                buf[(y * w + x) as usize] = 255;
            }
        }
    };
    let cp = c as u32;
    match cp {
        0x2800..=0x28FF => {
            // Dot numbering: bits 0-2 = left column rows 0-2, bits 3-5 =
            // right column rows 0-2, bit 6 = left row 3, bit 7 = right row 3.
            const DOTS: [(u32, u32); 8] = [
                (0, 0),
                (0, 1),
                (0, 2),
                (1, 0),
                (1, 1),
                (1, 2),
                (0, 3),
                (1, 3),
            ];
            let bits = cp - 0x2800;
            // Square dots filling ~80% of each 1/2 x 1/4 sub-cell.
            let (dw, dh) = (0.5, 0.25);
            let size = (dw * w as f32).min(dh * h as f32) * 0.8;
            let (sx, sy) = (size / w as f32, size / h as f32);
            for (i, (col, row)) in DOTS.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    let cx = (*col as f32 + 0.5) * dw;
                    let cy = (*row as f32 + 0.5) * dh;
                    fill(cx - sx / 2.0, cy - sy / 2.0, cx + sx / 2.0, cy + sy / 2.0);
                }
            }
        }
        0x2580 => fill(0.0, 0.0, 1.0, 0.5),
        0x2581..=0x2588 => fill(0.0, 1.0 - (cp - 0x2580) as f32 / 8.0, 1.0, 1.0),
        0x2589..=0x258F => fill(0.0, 0.0, (0x2590 - cp) as f32 / 8.0, 1.0),
        0x2590 => fill(0.5, 0.0, 1.0, 1.0),
        0x2594 => fill(0.0, 0.0, 1.0, 0.125),
        0x2595 => fill(0.875, 0.0, 1.0, 1.0),
        0x2596..=0x259F => {
            // Quadrants: upper-left, upper-right, lower-left, lower-right.
            let q: [bool; 4] = match cp {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259A => [true, false, false, true],
                0x259B => [true, true, true, false],
                0x259C => [true, true, false, true],
                0x259D => [false, true, false, false],
                0x259E => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let rects = [(0.0, 0.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)];
            for (on, (x, y)) in q.iter().zip(rects) {
                if *on {
                    fill(x, y, x + 0.5, y + 0.5);
                }
            }
        }
        _ => return None,
    }
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(buf: &[u8]) -> usize {
        buf.iter().filter(|&&v| v > 0).count()
    }

    #[test]
    fn two_sizes_share_one_atlas() {
        let font = std::path::Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf");
        if !font.exists() {
            return;
        }
        let mut r = FontRaster::new(font, &[], 32.0).unwrap();
        let (cw16, ch16, _) = r.metrics(16.0);
        assert!((cw16 * 2.0 - r.cell_w).abs() <= 1.0 && (ch16 * 2.0 - r.cell_h).abs() <= 1.0);
        let big = r.glyph('A', Style::default()).unwrap();
        let small = r.glyph_px('A', Style::default(), 16.0).unwrap();
        assert!(small.size[1] < big.size[1]);
        assert_ne!(small.uv, big.uv);
        // Block elements fill exactly one cell at each size.
        assert_eq!(
            r.glyph_px('█', Style::default(), 16.0).unwrap().size,
            [cw16, ch16]
        );
    }

    #[test]
    fn upscale_makes_blocks() {
        // A 2x2 checker scaled to 4x6: each source pixel becomes a 2x3 block.
        let low = [true, false, false, true];
        let out = upscale(&low, 2, 2, 4, 6);
        assert_eq!(out.iter().filter(|&&v| v == 255).count(), 12);
        assert_eq!(out[0], 255);
        assert_eq!(out[2], 0);
        assert_eq!(out[5 * 4 + 3], 255);
        assert_eq!(out[5 * 4], 0);
    }

    #[test]
    fn braille_dots() {
        let (w, h) = (16, 32);
        assert_eq!(coverage(&builtin_glyph('\u{2800}', w, h).unwrap()), 0);
        let one = coverage(&builtin_glyph('\u{2801}', w, h).unwrap());
        assert!(one > 0);
        assert_eq!(coverage(&builtin_glyph('\u{28FF}', w, h).unwrap()), one * 8);
        // Dot 1 is top-left: its pixels are in the top-left quarter.
        let b = builtin_glyph('\u{2801}', w, h).unwrap();
        for (i, v) in b.iter().enumerate() {
            if *v > 0 {
                assert!((i as u32 % w) < w / 2 && (i as u32 / w) < h / 4);
            }
        }
    }

    #[test]
    fn block_elements() {
        let (w, h) = (16, 32);
        let full = coverage(&builtin_glyph('█', w, h).unwrap());
        assert_eq!(full, (w * h) as usize);
        assert_eq!(coverage(&builtin_glyph('▄', w, h).unwrap()), full / 2);
        assert_eq!(coverage(&builtin_glyph('▁', w, h).unwrap()), full / 8);
        assert_eq!(coverage(&builtin_glyph('▌', w, h).unwrap()), full / 2);
        assert_eq!(coverage(&builtin_glyph('▏', w, h).unwrap()), full / 8);
        assert_eq!(coverage(&builtin_glyph('▙', w, h).unwrap()), full * 3 / 4);
        assert!(builtin_glyph('▒', w, h).is_none());
        assert!(builtin_glyph('a', w, h).is_none());
    }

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
