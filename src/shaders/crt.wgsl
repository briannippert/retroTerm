// Final composite: turns the flat terminal image into a glowing CRT tube.
struct Crt {
    a: vec4<f32>, // resolution.xy, time, curvature
    b: vec4<f32>, // scanlines, scanline period (px), mask, bloom
    c: vec4<f32>, // chromatic (px), vignette, flicker, noise
    d: vec4<f32>, // hum bar, glass, brightness, mono (0/1)
    e: vec4<f32>, // phosphor rgb, effects enabled (0/1)
    f: vec4<f32>, // beam scale x, beam scale y, power flash, bell flash
    g: vec4<f32>, // overscan (bezel), tube outline curvature, corner radius, degauss secs (<0 off)
    swatch: array<vec4<f32>, 4>, // uv rects that keep their true color
};

@group(0) @binding(0) var screen_tex: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> u: Crt;

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// Barrel distortion: corners bulge out, edge midpoints stay put.
// Must match `crt_map` in src/render/mod.rs (used for mouse picking).
fn barrel(uv: vec2<f32>, k: f32) -> vec2<f32> {
    var d = uv * 2.0 - 1.0;
    d = vec2<f32>(d.x * (1.0 + k * d.y * d.y), d.y * (1.0 + k * d.x * d.x));
    return d * 0.5 * u.g.x + 0.5;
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

fn sample_screen(t: vec2<f32>, res: vec2<f32>) -> vec3<f32> {
    let off = (t - 0.5) * 2.0 * u.c.x / res;
    let r = textureSampleLevel(screen_tex, samp, t + off, 0.0).r;
    let g = textureSampleLevel(screen_tex, samp, t, 0.0).g;
    let b = textureSampleLevel(screen_tex, samp, t - off, 0.0).b;
    return vec3<f32>(r, g, b);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let res = u.a.xy;
    let time = u.a.z;
    let mono = u.d.w > 0.5;
    let phos = u.e.rgb;
    let tint = select(vec3<f32>(1.0), phos, mono);

    if (u.e.w < 0.5) {
        // Effects off: a clean, flat (but still phosphor-tinted) screen.
        var flat_col = textureSampleLevel(screen_tex, samp, in.uv, 0.0).rgb;
        if (mono && !in_swatch(in.uv)) {
            flat_col = phos * luma(flat_col);
        }
        return vec4<f32>(flat_col, 1.0);
    }

    // Degauss: the coil's field shakes the picture and smears color purity.
    var dg = 0.0;
    if (u.g.w >= 0.0) {
        dg = smoothstep(0.0, 0.05, u.g.w) * exp(-u.g.w * 2.4);
    }
    var t = crt_map(in.uv);
    if (dg > 0.0) {
        let wob = vec2<f32>(sin(t.y * 23.0 + time * 47.0), sin(t.x * 17.0 + time * 39.0));
        let breathe = 1.0 + 0.02 * dg * sin(u.g.w * 6.2831853 * 7.0);
        t = (t - 0.5) * breathe + 0.5 + wob * 0.006 * dg;
    }
    // The glass outline bends more than the picture, so text stays legible.
    let tm = barrel(in.uv, u.g.y);
    let face = tube(tm, res);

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

    var col = sample_screen(tp, res) * beam;
    let glow = textureSampleLevel(bloom_tex, samp, tp, 0.0).rgb * beam * min(scale.x, scale.y);

    // Scanlines: bright content "blooms" over the gaps.
    let period = max(u.b.y, 2.0);
    let s = 0.5 + 0.5 * cos(6.2831853 * (t.y * res.y) / period);
    let lum = luma(col);
    col *= mix(1.0, s, u.b.x * (1.0 - 0.55 * clamp(lum, 0.0, 1.0)));

    // Aperture-grille mask on physical pixel columns.
    let m = u32(in.pos.x) % 3u;
    let lo = 1.0 - u.b.z;
    var mk = vec3<f32>(lo);
    if (m == 0u) { mk.r = 1.0; } else if (m == 1u) { mk.g = 1.0; } else { mk.b = 1.0; }
    col *= mk / (1.0 - u.b.z * 0.6667);

    // Color tubes get less glow so saturated colors don't wash out.
    col += glow * u.b.w * select(0.5, 1.0, mono);

    if (mono && !in_swatch(tp)) {
        let l = luma(col);
        col = phos * l + vec3<f32>(max(l - 0.85, 0.0) * 0.6);
    }

    // Degauss color swirl: rainbow blotches that drift and fade.
    if (dg > 0.0) {
        let a = t.x * 7.0 + t.y * 5.0 + sin(t.x * 3.0 - t.y * 4.0 + time * 3.0) * 2.0 + time * 5.0;
        let swirl = vec3<f32>(sin(a), sin(a + 2.094), sin(a + 4.189));
        let amount = dg * select(1.0, 0.6, mono);
        col = max(col * (1.0 + swirl * amount * 0.9) + luma(col) * swirl * amount * 0.25, vec3<f32>(0.0));
    }

    // Phosphor never quite reaches black.
    col += tint * 0.012;

    // Mains flicker and a slow rolling hum bar.
    col *= 1.0 - u.c.z * (0.5 + 0.5 * sin(time * 93.0 + sin(time * 13.0) * 2.0));
    let hb = fract(t.y * 0.6 - time * 0.09);
    col *= 1.0 + u.d.x * smoothstep(0.0, 0.5, hb) * smoothstep(1.0, 0.5, hb);

    // Static.
    col += (hash(in.pos.xy + fract(time * 7.13) * vec2<f32>(97.0, 61.0)) - 0.5) * u.c.w;

    // Vignette.
    let tc = clamp(t, vec2<f32>(0.0), vec2<f32>(1.0));
    let v = 16.0 * tc.x * tc.y * (1.0 - tc.x) * (1.0 - tc.y);
    col *= mix(1.0, pow(clamp(v, 0.0, 1.0), 0.35), u.c.y);

    // Power-on flash and visual bell.
    col += tint * (u.f.z * beam + u.f.w * 0.25);

    col *= u.d.z;

    // Glass reflection highlight.
    let gl = u.d.y * smoothstep(0.6, 0.0, length((in.uv - vec2<f32>(0.24, 0.16)) * vec2<f32>(1.0, 1.7)));
    col += vec3<f32>(gl);

    // Bezel with a faint reflection of the screen's glow.
    let out_d = length(max(abs(tm - 0.5) - 0.5, vec2<f32>(0.0)));
    let refl = textureSampleLevel(bloom_tex, samp, tc, 0.0).rgb * u.b.w;
    var bezel = vec3<f32>(0.03, 0.03, 0.034) * (0.6 + 0.4 * (1.0 - in.uv.y));
    bezel += tint * luma(refl) * 0.35 * exp(-out_d * 40.0);

    // Hue-preserving clip: scale down instead of clamping channels to white.
    col = max(col, vec3<f32>(0.0));
    let peak = max(col.r, max(col.g, col.b));
    if (peak > 1.0) {
        col = col / peak;
    }
    let final_col = mix(bezel, col, face);
    return vec4<f32>(final_col, 1.0);
}
