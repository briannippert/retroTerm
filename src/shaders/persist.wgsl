// Phosphor persistence. Each pixel remembers how bright it was when the
// beam last excited it (rgb) and how long ago that was (a). What it emits
// fades along a real phosphor's curve: a fast exponential plus a slow
// power-law tail, with a different speed per color channel.
@group(0) @binding(0) var cur: texture_2d<f32>;
@group(0) @binding(1) var prev: texture_2d<f32>;

struct Persist {
    a: vec4<f32>, // dt (s), time constant (s), tail weight, persistence on (0/1)
    b: vec4<f32>, // per-channel time-constant multipliers
};
@group(0) @binding(2) var<uniform> p: Persist;

struct Out {
    @location(0) state: vec4<f32>,
    @location(1) display: vec4<f32>,
};

fn decay(age: f32, tau: vec3<f32>, tail: f32) -> vec3<f32> {
    let fast = exp(-age / tau);
    let x = 1.0 + age / (tau * 3.0);
    return mix(fast, 1.0 / (x * x), tail);
}

fn max3(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b));
}

@fragment
fn fs_main(in: VsOut) -> Out {
    let px = vec2<i32>(in.pos.xy);
    let c = srgb_to_linear(max(textureLoad(cur, px, 0).rgb, vec3<f32>(0.0)));
    var o: Out;
    if (p.a.w < 0.5) {
        o.state = vec4<f32>(c, 0.0);
        o.display = vec4<f32>(c, 1.0);
        return o;
    }
    let h = textureLoad(prev, px, 0);
    let age = h.a + p.a.x;
    let tau = max(p.a.y * p.b.rgb, vec3<f32>(1e-4));
    var glow = h.rgb * decay(age, tau, p.a.z);
    glow = select(glow, vec3<f32>(0.0), glow < vec3<f32>(1.0 / 2048.0));
    // A fresh excitation at least as bright restarts the decay.
    if (max3(c) >= max3(glow)) {
        o.state = vec4<f32>(c, 0.0);
    } else {
        o.state = vec4<f32>(h.rgb, min(age, 60.0));
    }
    o.display = vec4<f32>(max(c, glow), 1.0);
    return o;
}
