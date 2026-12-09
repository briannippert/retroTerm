//! CRT power-on and power-off timing curves.

pub(crate) const POWER_OFF_SECS: f32 = 0.75;

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Beam (scale x, scale y, flash) while the tube warms up.
pub fn power_on_curve(t: f32) -> [f32; 3] {
    const LINE: f32 = 0.004;
    if t < 0.18 {
        [ease(t / 0.18).max(LINE), LINE, 1.0]
    } else if t < 0.6 {
        let p = ease((t - 0.18) / 0.42);
        [1.0, LINE + (1.0 - LINE) * p, 1.0 - p]
    } else {
        [1.0, 1.0, 0.0]
    }
}

/// Beam while switching off; `None` once the dot has faded.
pub fn power_off_curve(t: f32) -> Option<[f32; 3]> {
    const LINE: f32 = 0.004;
    if t < 0.22 {
        let p = ease(t / 0.22);
        Some([1.0, 1.0 - (1.0 - LINE) * p, p])
    } else if t < 0.45 {
        let p = ease((t - 0.22) / 0.23);
        Some([1.0 - (1.0 - LINE) * p, LINE, 1.0])
    } else if t < POWER_OFF_SECS {
        Some([LINE, LINE, 1.0 - (t - 0.45) / (POWER_OFF_SECS - 0.45)])
    } else {
        None
    }
}
