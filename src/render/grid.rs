//! Turns terminal cells into instanced quads and draws them offscreen.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::Match;
use alacritty_terminal::term::{Term, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use bytemuck::{Pod, Zeroable};

use super::atlas::{ATLAS_SIZE, FontRaster, Style};
use super::{Layout, SCENE_FORMAT};
use std::time::Instant;

use crate::menu::{DrawCmd, Ink, Metrics, Panel, Swatch};
use crate::tabs::Bar;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Instance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub kind: f32,
}

// ---------------------------------------------------------------- palette

/// Classic IBM VGA 16-color palette plus the xterm 256 cube.
pub struct Palette([Rgb; 269]);

impl Default for Palette {
    fn default() -> Self {
        const VGA: [u32; 16] = [
            0x000000, 0xAA0000, 0x00AA00, 0xAA5500, 0x0000AA, 0xAA00AA, 0x00AAAA, 0xAAAAAA,
            0x555555, 0xFF5555, 0x55FF55, 0xFFFF55, 0x5555FF, 0xFF55FF, 0x55FFFF, 0xFFFFFF,
        ];
        let rgb = |v: u32| Rgb {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        };
        let mut p = [Rgb { r: 0, g: 0, b: 0 }; 269];
        for (i, v) in VGA.iter().enumerate() {
            p[i] = rgb(*v);
        }
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        for i in 0..216 {
            p[16 + i] = Rgb {
                r: LEVELS[i / 36],
                g: LEVELS[(i / 6) % 6],
                b: LEVELS[i % 6],
            };
        }
        for i in 0..24 {
            let v = 8 + 10 * i as u8;
            p[232 + i] = Rgb { r: v, g: v, b: v };
        }
        p[NamedColor::Foreground as usize] = rgb(0xC8C8C8);
        p[NamedColor::Background as usize] = rgb(0x000000);
        p[NamedColor::Cursor as usize] = rgb(0xE0E0E0);
        for i in 0..8 {
            let c = p[i];
            p[NamedColor::DimBlack as usize + i] = dim(c);
        }
        p[NamedColor::BrightForeground as usize] = rgb(0xFFFFFF);
        p[NamedColor::DimForeground as usize] = dim(p[NamedColor::Foreground as usize]);
        Palette(p)
    }
}

fn dim(c: Rgb) -> Rgb {
    Rgb {
        r: (c.r as u32 * 2 / 3) as u8,
        g: (c.g as u32 * 2 / 3) as u8,
        b: (c.b as u32 * 2 / 3) as u8,
    }
}

impl Palette {
    /// Color at `index`, honoring OSC overrides held by the terminal.
    pub fn get(&self, colors: &Colors, index: usize) -> Rgb {
        colors[index].unwrap_or(self.0[index])
    }

    fn resolve(&self, colors: &Colors, color: Color, flags: Flags) -> Rgb {
        match color {
            Color::Spec(rgb) => {
                if flags.contains(Flags::DIM) {
                    dim(rgb)
                } else {
                    rgb
                }
            }
            Color::Named(mut n) => {
                if flags.contains(Flags::DIM) {
                    n = n.to_dim();
                } else if flags.contains(Flags::BOLD) {
                    n = n.to_bright();
                }
                self.get(colors, n as usize)
            }
            Color::Indexed(mut i) => {
                if flags.contains(Flags::BOLD) && i < 8 {
                    i += 8;
                }
                let c = self.get(colors, i as usize);
                if flags.contains(Flags::DIM) {
                    dim(c)
                } else {
                    c
                }
            }
        }
    }
}

pub fn to_f32(c: Rgb) -> [f32; 4] {
    [
        c.r as f32 / 255.0,
        c.g as f32 / 255.0,
        c.b as f32 / 255.0,
        1.0,
    ]
}

// ---------------------------------------------------------------- building

#[derive(Default)]
pub struct FrameCells {
    pub bg: Vec<Instance>,
    pub fg: Vec<Instance>,
    pub clear: [f32; 4],
    /// The cursor is on screen and not hidden by the program, so blinking
    /// changes the picture.
    pub cursor: bool,
    /// The cursor, when the CRT pass draws it instead of these cells.
    pub overlay: Option<CursorOverlay>,
}

/// A cursor drawn by the CRT pass, over the finished glow. Colors are sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorOverlay {
    /// Pixels: x0, y0, x1, y1.
    pub rect: [f32; 4],
    pub color: [f32; 4],
    /// Covers the whole cell, so the character shows in `clear`.
    pub block: bool,
    /// The cell's own colors, to find the character under a block.
    pub fg: [f32; 4],
    pub bg: [f32; 4],
}

impl FrameCells {
    pub fn add_pane(&mut self, other: Self, layout: &Layout) {
        self.bg.push(quad(
            [
                layout.origin_x,
                layout.origin_y,
                layout.cols as f32 * layout.cell_w,
                layout.rows as f32 * layout.cell_h,
            ],
            other.clear,
        ));
        self.bg.extend(other.bg);
        self.fg.extend(other.fg);
    }
    /// Rough average brightness of the frame (0..1) for a `w`x`h` px
    /// screen: background rects at full area, glyphs at about a third of
    /// their box, since that's how much of a cell a character's strokes
    /// cover. Cheap enough to run every frame on the CPU.
    pub fn picture_level(&self, w: f32, h: f32) -> f32 {
        let total = (w * h).max(1.0);
        let luma = |c: &[f32; 4]| (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) * c[3];
        let area = |r: &[f32; 4]| (r[2] * r[3]).max(0.0);
        let (mut lit, mut covered) = (0.0, 0.0);
        for i in &self.bg {
            lit += area(&i.rect) * luma(&i.color);
            covered += area(&i.rect);
        }
        for i in &self.fg {
            lit += area(&i.rect) * luma(&i.color) * 0.33;
        }
        let rest = (1.0 - covered / total).max(0.0);
        (lit / total + rest * luma(&self.clear)).clamp(0.0, 1.0)
    }
}

/// Search hits and the hovered link, in grid points.
#[derive(Default)]
pub struct Marks<'a> {
    pub matches: &'a [Match],
    pub current: Option<&'a Match>,
    pub link: Option<&'a Match>,
}

/// Find-bar match colors. Pure grays, so they read as brightness steps
/// under the mono phosphor tint.
const MATCH_BG: Rgb = Rgb {
    r: 0x70,
    g: 0x70,
    b: 0x70,
};
const CURRENT_BG: Rgb = Rgb {
    r: 0xff,
    g: 0xff,
    b: 0xff,
};
const CURRENT_FG: Rgb = Rgb { r: 0, g: 0, b: 0 };

pub struct CursorStyle {
    pub visible: bool,
    pub focused: bool,
    /// Leave a focused cursor to the CRT pass (see [`CursorOverlay`]).
    pub overlay: bool,
}

pub fn build<T: EventListener>(
    term: &Term<T>,
    raster: &mut FontRaster,
    palette: &Palette,
    layout: &Layout,
    cursor: CursorStyle,
    marks: &Marks,
) -> FrameCells {
    let content = term.renderable_content();
    let colors = content.colors;
    let default_bg = palette.get(colors, NamedColor::Background as usize);
    let (cw, ch) = (layout.cell_w, layout.cell_h);
    let mut out = FrameCells {
        bg: Vec::with_capacity(256),
        fg: Vec::with_capacity(layout.cols * layout.rows),
        clear: to_f32(default_bg),
        cursor: false,
        overlay: None,
    };

    let cursor_vp = point_to_viewport(content.display_offset, content.cursor.point);
    let cursor_shape = content.cursor.shape;
    out.cursor = cursor_shape != CursorShape::Hidden
        && cursor_vp.is_some_and(|c| c.line < layout.rows && c.column.0 < layout.cols);
    let selection = content.selection;

    for indexed in content.display_iter {
        let cell = indexed.cell;
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let Some(vp) = point_to_viewport(content.display_offset, indexed.point) else {
            continue;
        };
        let x = layout.origin_x + vp.column.0 as f32 * cw;
        let y = layout.origin_y + vp.line as f32 * ch;
        let width = if cell.flags.contains(Flags::WIDE_CHAR) {
            cw * 2.0
        } else {
            cw
        };

        let mut fg = palette.resolve(colors, cell.fg, cell.flags);
        let mut bg = palette.resolve(colors, cell.bg, cell.flags & !(Flags::BOLD | Flags::DIM));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selection.is_some_and(|s| s.contains(indexed.point)) {
            std::mem::swap(&mut fg, &mut bg);
            if fg == bg {
                fg = default_bg;
                bg = palette.get(colors, NamedColor::Foreground as usize);
            }
        }
        let point = indexed.point;
        if marks.current.is_some_and(|m| m.contains(&point)) {
            bg = CURRENT_BG;
            fg = CURRENT_FG;
        } else if marks.matches.iter().any(|m| m.contains(&point)) {
            bg = MATCH_BG;
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }

        let mut is_cursor = cursor_shape != CursorShape::Hidden
            && cursor_vp.is_some_and(|c| c.line == vp.line && c.column == vp.column);
        let cursor_color = colors[NamedColor::Cursor as usize].unwrap_or(fg);
        let thick = (ch / 12.0).round().max(1.0);
        if is_cursor && cursor.overlay && cursor.focused {
            let rect = match cursor_shape {
                CursorShape::Block => Some([x, y, x + width, y + ch]),
                CursorShape::Underline => Some([x, y + ch - 2.0 * thick, x + width, y + ch]),
                CursorShape::Beam => Some([x, y, x + 2.0 * thick, y + ch]),
                _ => None,
            };
            if let Some(rect) = rect {
                out.overlay = Some(CursorOverlay {
                    rect,
                    color: to_f32(cursor_color),
                    block: cursor_shape == CursorShape::Block,
                    fg: to_f32(fg),
                    bg: to_f32(bg),
                });
                // Its blinking no longer changes these cells.
                out.cursor = false;
                is_cursor = false;
            }
        }
        is_cursor &= cursor.visible;

        if is_cursor && cursor.focused && cursor_shape == CursorShape::Block {
            bg = cursor_color;
            fg = default_bg;
        }

        if bg != default_bg {
            out.bg.push(quad([x, y, width, ch], to_f32(bg)));
        }

        if is_cursor {
            let c = to_f32(cursor_color);
            let t = thick;
            match (cursor.focused, cursor_shape) {
                (true, CursorShape::Block) => {}
                (true, CursorShape::Underline) => {
                    out.bg.push(quad([x, y + ch - 2.0 * t, width, 2.0 * t], c))
                }
                (true, CursorShape::Beam) => out.bg.push(quad([x, y, 2.0 * t, ch], c)),
                _ => {
                    // Hollow block (unfocused or HollowBlock shape).
                    out.bg.push(quad([x, y, width, t], c));
                    out.bg.push(quad([x, y + ch - t, width, t], c));
                    out.bg.push(quad([x, y, t, ch], c));
                    out.bg.push(quad([x + width - t, y, t, ch], c));
                }
            }
        }

        let fgc = to_f32(fg);
        if cell.c != ' '
            && cell.c != '\t'
            && !cell.flags.contains(Flags::HIDDEN)
            && let Some(g) = raster.glyph(
                cell.c,
                Style {
                    bold: cell.flags.contains(Flags::BOLD),
                    italic: cell.flags.contains(Flags::ITALIC),
                },
            )
        {
            out.fg.push(Instance {
                rect: [x + g.offset[0], y + g.offset[1], g.size[0], g.size[1]],
                uv: g.uv,
                color: fgc,
                kind: 1.0,
            });
        }

        let line_h = (ch / 16.0).round().max(1.0);
        if cell.flags.intersects(Flags::ALL_UNDERLINES)
            || marks.link.is_some_and(|m| m.contains(&point))
        {
            out.fg
                .push(quad([x, y + ch - 2.0 * line_h, width, line_h], fgc));
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            out.fg
                .push(quad([x, y + (ch / 2.0).round(), width, line_h], fgc));
        }
    }
    out
}

/// Draw menu panels (and toasts) on top of the terminal, Turbo Vision
/// style. Returns the color-swatch rectangles in texture pixels, which the
/// CRT pass leaves untinted so they show their true color.
pub fn draw_overlay(
    panels: &[&Panel],
    raster: &mut FontRaster,
    menu_px: f32,
    m: &Metrics,
    now: Instant,
    out: &mut FrameCells,
) -> Vec<[f32; 4]> {
    const BG: [f32; 4] = [0.667, 0.667, 0.667, 1.0];
    const TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const DISABLED: [f32; 4] = [0.333, 0.333, 0.333, 1.0];
    const HOVER: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const HOVER_TEXT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
    const SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 0.6];

    let (cw, ch) = (m.cell_w, m.cell_h);
    let line = (ch / 16.0).round().max(1.0);
    let mut swatches = Vec::new();
    for panel in panels {
        let rows = panel.height();
        // Pop-in: reveal rows top-down.
        let visible = ((panel.reveal(now) * rows as f32).ceil() as usize).clamp(1, rows);
        let (x0, y0) = (panel.x, panel.y);
        let w = panel.width as f32 * cw;
        let h = visible as f32 * ch;

        out.fg.push(quad([x0 + w, y0 + ch, 2.0 * cw, h], SHADOW));
        out.fg
            .push(quad([x0 + 2.0 * cw, y0 + h, w - 2.0 * cw, ch], SHADOW));
        out.fg.push(quad([x0, y0, w, h], BG));

        let ink_color = |ink: Ink| match ink {
            Ink::Frame | Ink::Normal => TEXT,
            Ink::Hover => HOVER_TEXT,
            Ink::Disabled => DISABLED,
        };
        for cmd in panel.draw() {
            match cmd {
                DrawCmd::Highlight { col, row, w } if row < visible => {
                    out.fg.push(quad(
                        [
                            x0 + col as f32 * cw,
                            y0 + row as f32 * ch,
                            w as f32 * cw,
                            ch,
                        ],
                        HOVER,
                    ));
                }
                DrawCmd::Text {
                    col,
                    row,
                    text,
                    ink,
                } if row < visible => {
                    let color = ink_color(ink);
                    for (k, c) in text.chars().enumerate() {
                        if c == ' ' {
                            continue;
                        }
                        if let Some(g) = raster.glyph_px(c, Style::default(), menu_px) {
                            let x = x0 + (col + k) as f32 * cw;
                            let y = y0 + row as f32 * ch;
                            out.fg.push(Instance {
                                rect: [x + g.offset[0], y + g.offset[1], g.size[0], g.size[1]],
                                uv: g.uv,
                                color,
                                kind: 1.0,
                            });
                        }
                    }
                }
                DrawCmd::Underline { col, row, ink } if row < visible => {
                    let y = y0 + (row + 1) as f32 * ch - 2.0 * line;
                    out.fg
                        .push(quad([x0 + col as f32 * cw, y, cw, line], ink_color(ink)));
                }
                DrawCmd::Bar {
                    col,
                    row,
                    w,
                    frac,
                    ink,
                } if row < visible => {
                    let color = ink_color(ink);
                    let (x, bw) = (x0 + col as f32 * cw, w as f32 * cw);
                    let mid = y0 + row as f32 * ch + ch / 2.0;
                    // Track: a thin rule across the bar, with end ticks.
                    out.fg
                        .push(quad([x, (mid - line / 2.0).round(), bw, line], color));
                    out.fg
                        .push(quad([x, mid - ch * 0.25, line, ch * 0.5], color));
                    out.fg.push(quad(
                        [x + bw - line, mid - ch * 0.25, line, ch * 0.5],
                        color,
                    ));
                    // Fill: about half a cell tall, snapped to whole pixels.
                    let fw = (bw * frac).round();
                    if fw > 0.0 {
                        let r = [x, (mid - ch * 0.22).round(), fw, (ch * 0.44).round()];
                        out.fg.push(quad(r, color));
                    }
                }
                DrawCmd::Swatch {
                    col,
                    row,
                    w,
                    swatch,
                } if row < visible => {
                    // Inset by a pixel row so the swatch reads as a chip.
                    let rect = [
                        x0 + col as f32 * cw,
                        y0 + row as f32 * ch + 2.0 * line,
                        w as f32 * cw,
                        ch - 4.0 * line,
                    ];
                    let o = line;
                    out.fg.push(quad(
                        [
                            rect[0] - o,
                            rect[1] - o,
                            rect[2] + 2.0 * o,
                            rect[3] + 2.0 * o,
                        ],
                        TEXT,
                    ));
                    match swatch {
                        Swatch::Solid([r, g, b]) => out.fg.push(quad(rect, [r, g, b, 1.0])),
                        Swatch::Rainbow => {
                            let third = rect[2] / 3.0;
                            for (k, c) in [[1.0, 0.2, 0.2], [0.2, 1.0, 0.2], [0.3, 0.4, 1.0]]
                                .iter()
                                .enumerate()
                            {
                                let r = [rect[0] + k as f32 * third, rect[1], third, rect[3]];
                                out.fg.push(quad(r, [c[0], c[1], c[2], 1.0]));
                            }
                        }
                    }
                    swatches.push([rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]]);
                }
                _ => {}
            }
        }
    }
    swatches
}

/// Draw the tab bar in the top text row of `screen`, in the terminal font,
/// styled like the menus: gray bar, black text, and the active tab cut out
/// in the terminal's background color so it reads as the front tab.
pub fn draw_tab_bar(
    bar: &Bar,
    active: usize,
    raster: &mut FontRaster,
    screen: &Layout,
    out: &mut FrameCells,
) {
    const BAR: [f32; 4] = [0.667, 0.667, 0.667, 1.0];
    const TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const ACTIVE_TEXT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

    let (cw, ch) = (screen.cell_w, screen.cell_h);
    let (x0, y0) = (screen.origin_x, screen.origin_y);
    out.bg
        .push(quad([x0, y0, screen.cols as f32 * cw, ch], BAR));

    let segments = bar
        .tabs
        .iter()
        .enumerate()
        .map(|(i, s)| (s, i == active))
        .chain(bar.new_button.iter().map(|s| (s, false)));
    for (seg, is_active) in segments {
        let x = x0 + seg.col as f32 * cw;
        let color = if is_active {
            // Leave the divider cell gray so adjacent tabs stay distinct.
            let w = seg.width.saturating_sub(1).max(1) as f32 * cw;
            out.bg.push(quad([x, y0, w, ch], out.clear));
            ACTIVE_TEXT
        } else {
            TEXT
        };
        for (k, c) in seg.text.chars().enumerate() {
            if c == ' ' {
                continue;
            }
            if let Some(g) = raster.glyph(
                c,
                Style {
                    bold: is_active,
                    italic: false,
                },
            ) {
                let gx = x + k as f32 * cw;
                out.fg.push(Instance {
                    rect: [gx + g.offset[0], y0 + g.offset[1], g.size[0], g.size[1]],
                    uv: g.uv,
                    color,
                    kind: 1.0,
                });
            }
        }
    }
}

/// Loose characters at grid cells of `layout` (screensavers, burn-in
/// ghosts), each with its own color.
pub fn draw_chars(
    chars: impl IntoIterator<Item = (usize, usize, char, [f32; 4])>,
    raster: &mut FontRaster,
    layout: &Layout,
    out: &mut Vec<Instance>,
) {
    for (col, row, ch, color) in chars {
        if col >= layout.cols || row >= layout.rows || ch == ' ' {
            continue;
        }
        if let Some(g) = raster.glyph(ch, Style::default()) {
            let x = layout.origin_x + col as f32 * layout.cell_w;
            let y = layout.origin_y + row as f32 * layout.cell_h;
            out.push(Instance {
                rect: [x + g.offset[0], y + g.offset[1], g.size[0], g.size[1]],
                uv: g.uv,
                color,
                kind: 1.0,
            });
        }
    }
}

/// The find bar: one text row of `screen`, styled like the tab bar.
pub fn draw_find_bar(
    text: &str,
    row: usize,
    raster: &mut FontRaster,
    screen: &Layout,
    out: &mut FrameCells,
) {
    // Opaque rows cover glyphs from all panes, drawn in a separate pass.
    let y = screen.origin_y + row as f32 * screen.cell_h;
    out.fg
        .retain(|g| !(y..y + screen.cell_h).contains(&(g.rect[1] + g.rect[3] * 0.5)));
    const BAR: [f32; 4] = [0.667, 0.667, 0.667, 1.0];
    const TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    let (cw, ch) = (screen.cell_w, screen.cell_h);
    let x0 = screen.origin_x;
    let y0 = screen.origin_y + row.min(screen.rows.saturating_sub(1)) as f32 * ch;
    out.bg
        .push(quad([x0, y0, screen.cols as f32 * cw, ch], BAR));
    for (k, c) in text.chars().take(screen.cols).enumerate() {
        if c == ' ' {
            continue;
        }
        if let Some(g) = raster.glyph(c, Style::default()) {
            let gx = x0 + k as f32 * cw;
            out.fg.push(Instance {
                rect: [gx + g.offset[0], y0 + g.offset[1], g.size[0], g.size[1]],
                uv: g.uv,
                color: TEXT,
                kind: 1.0,
            });
        }
    }
}

fn quad(rect: [f32; 4], color: [f32; 4]) -> Instance {
    Instance {
        rect,
        uv: [0.0; 4],
        color,
        kind: 0.0,
    }
}

// ---------------------------------------------------------------- GPU

pub struct GridPipeline {
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    atlas: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    capacity: usize,
}

impl GridPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grid"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/grid.wgsl").into()),
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grid globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas.create_view(&Default::default());
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grid bgl"),
            entries: &[
                super::uniform_entry(0, wgpu::ShaderStages::VERTEX),
                super::texture_entry(1, false),
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grid bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grid layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let attrs =
            wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("grid pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let capacity = 4096;
        let instances = Self::make_buffer(device, capacity);
        GridPipeline {
            pipeline,
            globals,
            atlas,
            bind_group,
            instances,
            capacity,
        }
    }

    fn make_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grid instances"),
            size: (capacity * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn upload_atlas(&self, queue: &wgpu::Queue, raster: &mut FontRaster) {
        let Some(rows) = raster.dirty.take() else {
            return;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: rows.start,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &raster.pixels[(rows.start * ATLAS_SIZE) as usize..(rows.end * ATLAS_SIZE) as usize],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ATLAS_SIZE),
                rows_per_image: Some(rows.end - rows.start),
            },
            wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: rows.end - rows.start,
                depth_or_array_layers: 1,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        cells: &FrameCells,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
    ) {
        let total = cells.bg.len() + cells.fg.len();
        if total > self.capacity {
            self.capacity = total.next_power_of_two();
            self.instances = Self::make_buffer(device, self.capacity);
        }
        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::cast_slice(&[size.0 as f32, size.1 as f32, 0.0, 0.0]),
        );
        if !cells.bg.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&cells.bg));
        }
        if !cells.fg.is_empty() {
            let off = (cells.bg.len() * std::mem::size_of::<Instance>()) as u64;
            queue.write_buffer(&self.instances, off, bytemuck::cast_slice(&cells.fg));
        }
        let [r, g, b, _] = cells.clear;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grid pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: r as f64,
                        g: g as f64,
                        b: b as f64,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if total > 0 {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..4, 0..total as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_level_tracks_lit_area() {
        let inst = |rect, v| Instance {
            rect,
            uv: [0.0; 4],
            color: [v, v, v, 1.0],
            kind: 0.0,
        };
        let dark = FrameCells {
            bg: Vec::new(),
            fg: Vec::new(),
            clear: [0.0, 0.0, 0.0, 1.0],
            cursor: false,
            overlay: None,
        };
        assert_eq!(dark.picture_level(100.0, 100.0), 0.0);
        // A white background over half the screen.
        let half = FrameCells {
            bg: vec![inst([0.0, 0.0, 100.0, 50.0], 1.0)],
            ..dark
        };
        assert!((half.picture_level(100.0, 100.0) - 0.5).abs() < 1e-5);
        // Text counts for less than its boxes.
        let text = FrameCells {
            bg: Vec::new(),
            fg: vec![inst([0.0, 0.0, 100.0, 100.0], 1.0)],
            clear: [0.0, 0.0, 0.0, 1.0],
            cursor: false,
            overlay: None,
        };
        let l = text.picture_level(100.0, 100.0);
        assert!(l > 0.2 && l < 0.5, "{l}");
    }
}
