//! Screensavers: text-mode animations drawn in place of the terminal, so
//! they get the full CRT treatment.
//!
//! Pure simulation (`step`) plus a list of glyphs to draw (`glyphs`), with a
//! seeded RNG, so they're testable without a window.

use crate::config::SaverKind;

/// One character of a screensaver frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub col: usize,
    pub row: usize,
    pub ch: char,
    /// 0..1
    pub bright: f32,
}

struct Rng(u32);

impl Rng {
    /// 0..1
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

struct Star {
    x: f32,
    y: f32,
    z: f32,
}

struct Drop {
    head: f32,
    speed: f32,
    len: usize,
    seed: u32,
}

const LOGO: [&str; 3] = ["╔═══════════╗", "║ retroTerm ║", "╚═══════════╝"];
const RAIN_CHARS: &[char] = &[
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F', '<', '>', '=',
    '+', '*', '#', '%', '&', '?', '$', '@', '░', '▒', '│', '┤', '╡', '╢', '╖', '╕',
];

pub struct Saver {
    pub kind: SaverKind,
    rng: Rng,
    time: f32,
    cols: usize,
    rows: usize,
    stars: Vec<Star>,
    drops: Vec<Drop>,
    /// Logo top-left (cells), velocity (cells/s), flash after a bounce.
    logo: [f32; 4],
    flash: f32,
}

fn hash(a: u32, b: u32, c: u32) -> u32 {
    let mut h =
        a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

impl Saver {
    pub fn new(kind: SaverKind, seed: u32) -> Self {
        Saver {
            kind,
            rng: Rng(seed | 1),
            time: 0.0,
            cols: 0,
            rows: 0,
            stars: Vec::new(),
            drops: Vec::new(),
            logo: [0.0; 4],
            flash: 0.0,
        }
    }

    /// Whether frames change over time (Blank doesn't).
    pub fn animated(&self) -> bool {
        !matches!(self.kind, SaverKind::Blank | SaverKind::Off)
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        let r = &mut self.rng;
        let n = (cols * rows / 25).clamp(40, 500);
        self.stars = (0..n)
            .map(|_| Star {
                x: r.range(-1.0, 1.0),
                y: r.range(-1.0, 1.0),
                z: r.range(0.05, 1.0),
            })
            .collect();
        self.drops = (0..cols)
            .map(|_| Drop {
                head: -r.range(0.0, rows as f32 * 1.5),
                speed: r.range(6.0, 22.0),
                len: r.range(4.0, (rows as f32 * 0.6).max(5.0)) as usize,
                seed: (r.next() * u32::MAX as f32) as u32,
            })
            .collect();
        let w = LOGO[0].chars().count() as f32;
        let h = LOGO.len() as f32;
        self.logo = [
            r.range(0.0, (cols as f32 - w).max(0.0)),
            r.range(0.0, (rows as f32 - h).max(0.0)),
            if r.next() < 0.5 { 7.0 } else { -7.0 },
            if r.next() < 0.5 { 3.5 } else { -3.5 },
        ];
    }

    /// Advance `dt` seconds on a `cols` x `rows` screen.
    pub fn step(&mut self, dt: f32, cols: usize, rows: usize) {
        if (cols, rows) != (self.cols, self.rows) {
            self.resize(cols, rows);
        }
        // A long stall (suspend, debugger) shouldn't teleport everything.
        let dt = dt.clamp(0.0, 0.1);
        self.time += dt;
        match self.kind {
            SaverKind::Starfield => {
                for i in 0..self.stars.len() {
                    let s = &mut self.stars[i];
                    s.z -= dt * 0.3;
                    let out = s.z <= 0.05 || (s.x / s.z).abs() > 1.0 || (s.y / s.z).abs() > 1.0;
                    if out {
                        let (x, y) = (self.rng.range(-1.0, 1.0), self.rng.range(-1.0, 1.0));
                        *s = Star { x, y, z: 1.0 };
                    }
                }
            }
            SaverKind::Rain => {
                for i in 0..self.drops.len() {
                    let d = &mut self.drops[i];
                    d.head += d.speed * dt;
                    if d.head - d.len as f32 > rows as f32 {
                        d.head = -self.rng.range(0.0, rows as f32 * 0.5);
                        d.speed = self.rng.range(6.0, 22.0);
                        d.seed = (self.rng.next() * u32::MAX as f32) as u32;
                    }
                }
            }
            SaverKind::Bounce => {
                let w = LOGO[0].chars().count() as f32;
                let h = LOGO.len() as f32;
                let [x, y, vx, vy] = &mut self.logo;
                *x += *vx * dt;
                *y += *vy * dt;
                let (max_x, max_y) = ((cols as f32 - w).max(0.0), (rows as f32 - h).max(0.0));
                let mut hit = false;
                if *x < 0.0 || *x > max_x {
                    *vx = -*vx;
                    *x = x.clamp(0.0, max_x);
                    hit = true;
                }
                if *y < 0.0 || *y > max_y {
                    *vy = -*vy;
                    *y = y.clamp(0.0, max_y);
                    hit = true;
                }
                self.flash = if hit {
                    1.0
                } else {
                    (self.flash - dt * 2.0).max(0.0)
                };
            }
            SaverKind::Blank | SaverKind::Off => {}
        }
    }

    /// The current frame.
    pub fn glyphs(&self) -> Vec<Glyph> {
        let (cols, rows) = (self.cols, self.rows);
        let mut out = Vec::new();
        let mut put = |col: i64, row: i64, ch: char, bright: f32| {
            if col >= 0 && row >= 0 && (col as usize) < cols && (row as usize) < rows {
                out.push(Glyph {
                    col: col as usize,
                    row: row as usize,
                    ch,
                    bright: bright.clamp(0.0, 1.0),
                });
            }
        };
        match self.kind {
            SaverKind::Starfield => {
                let (cx, cy) = (cols as f32 / 2.0, rows as f32 / 2.0);
                for s in &self.stars {
                    let col = (cx + s.x / s.z * cx).floor() as i64;
                    let row = (cy + s.y / s.z * cy).floor() as i64;
                    let ch = if s.z > 0.66 {
                        '.'
                    } else if s.z > 0.33 {
                        '+'
                    } else {
                        '*'
                    };
                    put(col, row, ch, 1.15 - s.z);
                }
            }
            SaverKind::Rain => {
                let tick = (self.time * 6.0) as u32;
                for (col, d) in self.drops.iter().enumerate() {
                    let head = d.head.floor() as i64;
                    for k in 0..d.len as i64 {
                        let row = head - k;
                        // Characters flicker to new ones now and then.
                        let h = hash(d.seed, row as u32, tick / (1 + (k as u32 % 3)));
                        let ch = RAIN_CHARS[h as usize % RAIN_CHARS.len()];
                        let bright = if k == 0 {
                            1.0
                        } else {
                            0.85 * (1.0 - k as f32 / d.len as f32)
                        };
                        put(col as i64, row, ch, bright);
                    }
                }
            }
            SaverKind::Bounce => {
                let (x, y) = (self.logo[0].round() as i64, self.logo[1].round() as i64);
                let bright = 0.75 + 0.25 * self.flash;
                for (r, line) in LOGO.iter().enumerate() {
                    for (c, ch) in line.chars().enumerate() {
                        if ch != ' ' {
                            put(x + c as i64, y + r as i64, ch, bright);
                        }
                    }
                }
            }
            SaverKind::Blank | SaverKind::Off => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: SaverKind, cols: usize, rows: usize, secs: f32) -> Saver {
        let mut s = Saver::new(kind, 42);
        let mut t = 0.0;
        while t < secs {
            s.step(1.0 / 60.0, cols, rows);
            for g in s.glyphs() {
                assert!(
                    g.col < cols && g.row < rows,
                    "{kind:?} {g:?} out of {cols}x{rows}"
                );
                assert!((0.0..=1.0).contains(&g.bright));
            }
            t += 1.0 / 60.0;
        }
        s
    }

    #[test]
    fn every_saver_stays_on_screen() {
        for kind in SaverKind::ALL {
            for (c, r) in [(100, 30), (20, 5), (3, 2), (240, 70)] {
                run(kind, c, r, 3.0);
            }
        }
    }

    #[test]
    fn savers_draw_something_and_move() {
        for kind in [SaverKind::Starfield, SaverKind::Rain, SaverKind::Bounce] {
            let a = run(kind, 80, 25, 2.0);
            let ga = a.glyphs();
            assert!(!ga.is_empty(), "{kind:?} draws nothing");
            let mut b = a;
            b.step(0.1, 80, 25);
            assert_ne!(ga, b.glyphs(), "{kind:?} doesn't move");
            assert!(b.animated());
        }
        let blank = run(SaverKind::Blank, 80, 25, 1.0);
        assert!(blank.glyphs().is_empty() && !blank.animated());
    }

    #[test]
    fn bouncing_logo_bounces() {
        let mut s = Saver::new(SaverKind::Bounce, 7);
        s.step(0.0, 30, 8);
        let start = s.logo;
        // Long enough to cross the screen several times.
        for _ in 0..600 {
            s.step(0.05, 30, 8);
        }
        assert_ne!(start[2].signum() * start[3].signum(), 0.0);
        let g = s.glyphs();
        assert_eq!(g.len(), 13 * 2 + 2 + 9, "the whole logo stays visible");
        assert!(g.iter().any(|g| g.ch == 'r'));
    }

    #[test]
    fn huge_time_steps_are_clamped() {
        let mut s = Saver::new(SaverKind::Bounce, 3);
        s.step(0.0, 40, 10);
        let before = s.logo;
        s.step(3600.0, 40, 10);
        assert!((s.logo[0] - before[0]).abs() <= 1.0);
    }
}
