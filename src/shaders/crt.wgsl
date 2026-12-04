// Final composite: turns the flat terminal image into a glowing CRT tube.
// Everything up to the sRGB encode at the end is linear light.
struct Crt {
    a: vec4<f32>, // resolution.xy, time, curvature
    b: vec4<f32>, // scanlines, scanline period (px), mask, bloom
    c: vec4<f32>, // convergence (px), vignette, flicker, noise
    d: vec4<f32>, // hum bar, glass, brightness, mono (0/1)
    e: vec4<f32>, // phosphor rgb (sRGB), effects enabled (0/1)
    f: vec4<f32>, // beam scale x, beam scale y, power flash, bell flash
    g: vec4<f32>, // overscan (bezel), tube outline curvature, corner radius, degauss secs (<0 off)
    h: vec4<f32>, // scanline phase (px), mask type (0 grille, 1 slot, 2 shadow), cylindrical (0/1), HiDPI scale
    i: vec4<f32>, // beam-sim subframes per 60 Hz frame (<2 off), subframe index, frame gain (flicker × brightness), output is sRGB-encoded by hardware (0/1)
    swatch: array<vec4<f32>, 4>, // uv rects that keep their true color
};

@group(0) @binding(0) var screen_tex: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> u: Crt;
@group(0) @binding(4) var halo_tex: texture_2d<f32>;

const TAU: f32 = 6.2831853;
// Mains (60 Hz) beating against a 59.94 Hz picture: one roll per ~16 s.
const HUM_BEAT_HZ: f32 = 0.06;

// Barrel distortion: corners bulge out, edge midpoints stay put. A
// cylindrical (flat-vertical) tube only bows the horizontal lines.
// Must match `crt_map` in src/render/mod.rs (used for mouse picking).
fn barrel(uv: vec2<f32>, k: f32) -> vec2<f32> {
    let d = uv * 2.0 - 1.0;
    let x = select(d.x * (1.0 + k * d.y * d.y), d.x, u.h.z > 0.5);
    let w = vec2<f32>(x, d.y * (1.0 + k * d.x * d.x));
    return w * 0.5 * u.g.x + 0.5;
}

fn crt_map(uv: vec2<f32>) -> vec2<f32> {
    return barrel(uv, u.a.w);
}

// Whether texture uv `p` lies in one of the menu's color swatches.
fn in_swatch(p: vec2<f32>) -> bool {
    var hit = false;
    for (var k = 0; k < 4; k++) {
        let r = u.swatch[k];
        hit = hit || (p.x >= r.x && p.y >= r.y && p.x < r.z && p.y < r.w);
    }
    return hit;
}

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q = q + dot(q, q + 45.32);
    return fract(q.x * q.y);
}

// 1 inside the rounded-rectangle tube face, 0 outside, anti-aliased edge.
fn tube(t: vec2<f32>, res: vec2<f32>) -> f32 {
    // No bezel and square corners (fullscreen): the face is the whole window.
    if (u.g.x <= 1.0 && u.g.z <= 0.0) {
        return 1.0;
    }
    let r = u.g.z * min(res.x, res.y);
    let px = t * res;
    let q = abs(px - res * 0.5) - (res * 0.5 - vec2<f32>(r));
    let dist = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    return clamp(0.5 - dist / 1.5, 0.0, 1.0);
}

// The picture at texture pixel `p`, smeared horizontally by `soft` px where
// the beam is out of focus. Bilinear filtering already gives the slight
// softness of the video amplifier, so in focus it's a single tap.
fn video(p: vec2<f32>, soft: f32, res: vec2<f32>) -> vec3<f32> {
    if (soft < 0.25) {
        return textureSampleLevel(screen_tex, samp, p / res, 0.0).rgb;
    }
    let a = textureSampleLevel(screen_tex, samp, (p - vec2<f32>(soft, 0.0)) / res, 0.0).rgb;
    let b = textureSampleLevel(screen_tex, samp, (p + vec2<f32>(soft, 0.0)) / res, 0.0).rgb;
    return 0.5 * (a + b);
}

// Scanlines as beam profiles. Each line is a gaussian spot whose width grows
// with brightness: dim lines are thin with dark gaps, bright lines swell and
// fill them. The profile is normalized so a line's average brightness stays
// the same however wide it is. Returns the gain at `y` px for a line of
// luminance `level`. (Only the two nearest lines matter at these widths.)
fn beam_profile(y: f32, level: f32) -> f32 {
    let period = max(u.b.y, 2.0);
    let v = (y - u.h.x) / period - 0.5;
    let f = v - floor(v);
    let sig = mix(0.15, 0.30, sqrt(clamp(level, 0.0, 1.0)));
    let k = -0.5 / (sig * sig);
    let g = exp(k * f * f) + exp(k * (1.0 - f) * (1.0 - f));
    return mix(1.0, g / (sig * 2.5066283), min(u.b.x * 1.5, 1.0));
}

// The color tube's phosphor mask in texture pixels, so it curves with the
// glass. Smooth (cosine) profiles avoid harsh moiré at small pitches.
fn mask(p: vec2<f32>) -> vec3<f32> {
    let m = u.b.z;
    let pitch = 3.0 * max(u.h.w, 1.0);
    let kind = u32(u.h.y + 0.5);
    let ph = vec3<f32>(0.0, 1.0 / 3.0, 2.0 / 3.0);
    var w: vec3<f32>;
    var mean: f32;
    if (kind == 2u) {
        // Shadow mask: dot triads, alternate rows shifted half a triad.
        let rh = pitch * 0.866;
        let row = floor(p.y / rh);
        let x = p.x / pitch + 0.5 * (row - 2.0 * floor(row * 0.5));
        let fy = fract(p.y / rh);
        // Rows of dots blur together at this pitch: keep their gaps shallow.
        let dots = 0.7 + 0.3 * (0.5 - 0.5 * cos(TAU * fy));
        w = (0.5 + 0.5 * cos(TAU * (x - ph))) * dots;
        mean = 0.5 * 0.85;
    } else {
        w = 0.5 + 0.5 * cos(TAU * (p.x / pitch - ph));
        mean = 0.5;
        if (kind == 1u) {
            // Slot mask: stripes broken into slots, staggered per triad.
            let col = floor(p.x / pitch);
            let fy = fract(p.y / (pitch * 1.5) + 0.5 * (col - 2.0 * floor(col * 0.5)));
            let gate = smoothstep(0.0, 0.12, fy) * smoothstep(1.0, 0.88, fy);
            w *= gate;
            mean = 0.5 * 0.86;
        }
    }
    return ((1.0 - m) + m * w) / ((1.0 - m) + m * mean);
}

// Average picture level (0..1) from the coarse halation buffer: drives the
// high-voltage sag that makes a bright picture grow and dim slightly.
fn picture_level() -> f32 {
    var s = textureSampleLevel(halo_tex, samp, vec2<f32>(0.5, 0.5), 0.0).rgb;
    s += textureSampleLevel(halo_tex, samp, vec2<f32>(0.25, 0.3), 0.0).rgb;
    s += textureSampleLevel(halo_tex, samp, vec2<f32>(0.75, 0.7), 0.0).rgb;
    return clamp(luma(s) / 3.0, 0.0, 1.0);
}

// Light a pixel has emitted x subframes after the beam passed, if it must
// emit c in total at no more than 1 per subframe: full output until its
// share of the frame is spent (so bright pixels spill into later subframes).
fn emitted(x: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    return min(x, max(c, vec3<f32>(0.0)));
}

// The bezel around the glass, with a faint reflection of the screen's glow.
fn bezel(uv: vec2<f32>, tm: vec2<f32>, t: vec2<f32>) -> vec3<f32> {
    let tc = clamp(t, vec2<f32>(0.0), vec2<f32>(1.0));
    let out_d = length(max(abs(tm - 0.5) - 0.5, vec2<f32>(0.0)));
    let refl = sqrt(luma(textureSampleLevel(bloom_tex, samp, tc, 0.0).rgb)) * u.b.w;
    var b = vec3<f32>(0.03, 0.03, 0.034) * (0.6 + 0.4 * (1.0 - uv.y));
    b += u.e.rgb * refl * 0.35 * exp(-out_d * 40.0);
    // Defined in sRGB; returned in the gamma-2 space the details use.
    return sqrt(srgb_to_linear(b));
}

// Linear color out: the hardware encodes sRGB when it can (u.i.w).
fn out_linear(c: vec3<f32>) -> vec4<f32> {
    if (u.i.w > 0.5) {
        return vec4<f32>(c, 1.0);
    }
    return vec4<f32>(linear_to_srgb(c), 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let res = u.a.xy;
    let time = u.a.z;
    let mono = u.d.w > 0.5;
    let tint_g = u.e.rgb;
    let phos = srgb_to_linear(tint_g);
    let tint = select(vec3<f32>(1.0), phos, mono);

    if (u.e.w < 0.5) {
        // Effects off: a clean, flat (but still phosphor-tinted) screen.
        var flat_col = textureSampleLevel(screen_tex, samp, in.uv, 0.0).rgb;
        if (mono && !in_swatch(in.uv)) {
            flat_col = phos * luma(flat_col);
        }
        return out_linear(flat_col);
    }

    // Degauss: the coil's field shakes the picture and smears color purity.
    var dg = 0.0;
    if (u.g.w >= 0.0) {
        dg = smoothstep(0.0, 0.05, u.g.w) * exp(-u.g.w * 2.4);
    }
    var t = crt_map(in.uv);
    // High-voltage sag: a bright picture grows a little.
    let apl = picture_level();
    t = (t - 0.5) * (1.0 - 0.006 * apl) + 0.5;
    if (dg > 0.0) {
        let wob = vec2<f32>(sin(t.y * 23.0 + time * 47.0), sin(t.x * 17.0 + time * 39.0));
        let breathe = 1.0 + 0.02 * dg * sin(u.g.w * TAU * 7.0);
        t = (t - 0.5) * breathe + 0.5 + wob * 0.006 * dg;
    }
    // The glass outline bends more than the picture, so text stays legible.
    let tm = barrel(in.uv, u.g.y);
    let face = tube(tm, res);
    if (face <= 0.0) {
        // Bezel only: skip the picture.
        let b = bezel(in.uv, tm, t);
        return out_linear(b * b);
    }

    // Power-on/off: the picture is squeezed into the visible beam area.
    let scale = max(u.f.xy, vec2<f32>(1e-3));
    let half_ext = max(scale * 0.5, 2.0 / res);
    let rel = t - 0.5;
    let edge = 1.0 / res;
    var beam = (1.0 - smoothstep(half_ext.x - edge.x, half_ext.x + edge.x, abs(rel.x)))
             * (1.0 - smoothstep(half_ext.y - edge.y, half_ext.y + edge.y, abs(rel.y)));
    // At full size the picture runs to the glass; where curvature reaches
    // past the texture, the clamped edge (background) shows, not black.
    if (scale.x >= 1.0 && scale.y >= 1.0) {
        beam = 1.0;
    }
    let tp = rel / scale + 0.5;
    var p = tp * res;

    // Horizontal sync jitter: whole scanlines wobble sideways a little.
    let hdpi = max(u.h.w, 1.0);
    let line = floor(p.y / max(u.b.y, 2.0));
    let jit = hash(vec2<f32>(line, floor(time * 60.0))) - 0.5;
    p.x += jit * u.c.w * 6.0 * hdpi;

    // Sampling: one gun for a mono tube (focus softens toward the edges),
    // three misconverged guns for a color tube. The scanline profile follows
    // the picture's luminance.
    let dd = tp * 2.0 - 1.0;
    let conv = u.c.x;
    var col: vec3<f32>;
    if (mono) {
        col = video(p, conv * 0.45 * dot(dd, dd), res);
    } else if (conv > 0.0) {
        let off_r = conv * (vec2<f32>(0.35, 0.10) + vec2<f32>(0.65 * dd.x * abs(dd.x), 0.40 * dd.x * dd.y));
        let off_b = conv * (vec2<f32>(-0.30, -0.15) + vec2<f32>(-0.55 * dd.x * abs(dd.x), -0.35 * dd.y * abs(dd.y)));
        col = vec3<f32>(
            textureSampleLevel(screen_tex, samp, (p + off_r) / res, 0.0).r,
            textureSampleLevel(screen_tex, samp, p / res, 0.0).g,
            textureSampleLevel(screen_tex, samp, (p + off_b) / res, 0.0).b,
        );
    } else {
        col = video(p, 0.0, res);
    }
    col *= beam_profile(p.y, luma(col));
    if (!mono) {
        // Monochrome tubes have one continuous phosphor; only color has a mask.
        col *= mask(p);
    }
    col *= beam;

    // Glow: a tight bloom around bright strokes plus wide halation from
    // light bouncing around inside the faceplate.
    let glow = textureSampleLevel(bloom_tex, samp, tp, 0.0).rgb;
    let halo = textureSampleLevel(halo_tex, samp, tp, 0.0).rgb;
    let gain = u.b.w * select(0.5, 1.0, mono) * beam * min(scale.x, scale.y);
    col += (glow * 0.25 + halo * 0.05) * gain;

    if (mono && !in_swatch(tp)) {
        let l = luma(col);
        col = phos * l + vec3<f32>(max(l - 0.7, 0.0) * 0.5);
    }

    // Degauss color swirl: rainbow blotches that drift and fade.
    if (dg > 0.0) {
        let a = t.x * 7.0 + t.y * 5.0 + sin(t.x * 3.0 - t.y * 4.0 + time * 3.0) * 2.0 + time * 5.0;
        let swirl = vec3<f32>(sin(a), sin(a + 2.094), sin(a + 4.189));
        let amount = dg * select(1.0, 0.6, mono);
        col = max(col * (1.0 + swirl * amount * 0.9) + luma(col) * swirl * amount * 0.25, vec3<f32>(0.0));
    }

    // Phosphor never quite reaches black.
    col += tint * 0.0008;

    // Mains flicker and brightness (one gain for the whole frame, computed
    // on the CPU), then the slow rolling hum bar.
    col *= u.i.z;
    let hb = fract(t.y - time * HUM_BEAT_HZ);
    col *= 1.0 + u.d.x * smoothstep(0.0, 0.5, hb) * smoothstep(1.0, 0.5, hb);

    // Vignette.
    let tc = clamp(t, vec2<f32>(0.0), vec2<f32>(1.0));
    let v = 16.0 * tc.x * tc.y * (1.0 - tc.x) * (1.0 - tc.y);
    col *= mix(1.0, pow(clamp(v, 0.0, 1.0), 0.35), u.c.y);

    // The beam-current limiter dims bright pictures a little.
    col *= 1.0 - 0.12 * apl;

    // Hue-preserving clip: scale down instead of clamping channels to white.
    col = max(col, vec3<f32>(0.0));
    let peak = max(col.r, max(col.g, col.b));
    if (peak > 1.0) {
        col = col / peak;
    }

    // Beam simulation on high-refresh displays: each 60 Hz frame is split
    // into subframes and only the rows the beam just swept light up, then
    // fade. Bright pixels spill into later subframes so the average over a
    // frame still equals the picture.
    let subframes = u.i.x;
    if (subframes >= 2.0) {
        var a = u.i.y + 1.0 - t.y * subframes;
        a -= subframes * (ceil(a / subframes) - 1.0); // into (0, subframes]
        let total = col * subframes;
        col = emitted(vec3<f32>(a), total) - emitted(vec3<f32>(max(a - 1.0, 0.0)), total);
        // The subframe the beam arrives in also carries the end of the
        // previous frame's emission.
        if (a < 1.0) {
            col += emitted(vec3<f32>(subframes), total) - emitted(vec3<f32>(subframes + a - 1.0), total);
        }
    }

    // Surface details (flash, grain, glass glare, bezel) are added on top of
    // the encoded picture; gamma 2 is close enough for them and cheap.
    var g = sqrt(col);
    g += tint_g * (u.f.z * beam + u.f.w * 0.25);
    g += (hash(in.pos.xy + fract(time * 7.13) * vec2<f32>(97.0, 61.0)) - 0.5) * u.c.w * 0.5;
    let gl = u.d.y * smoothstep(0.6, 0.0, length((in.uv - vec2<f32>(0.24, 0.16)) * vec2<f32>(1.0, 1.7)));
    g = clamp(g + vec3<f32>(gl), vec3<f32>(0.0), vec3<f32>(1.0));
    if (face < 1.0) {
        g = mix(bezel(in.uv, tm, t), g, face);
    }
    return out_linear(g * g);
}
