// Separable gaussian (5 bilinear taps ~ 9 texels) for the bloom glow.
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> b: vec4<f32>; // xy = step in uv

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let d = b.xy;
    var c = textureSampleLevel(src, samp, in.uv, 0.0).rgb * 0.2270270270;
    c += textureSampleLevel(src, samp, in.uv + d * 1.3846153846, 0.0).rgb * 0.3162162162;
    c += textureSampleLevel(src, samp, in.uv - d * 1.3846153846, 0.0).rgb * 0.3162162162;
    c += textureSampleLevel(src, samp, in.uv + d * 3.2307692308, 0.0).rgb * 0.0702702703;
    c += textureSampleLevel(src, samp, in.uv - d * 3.2307692308, 0.0).rgb * 0.0702702703;
    return vec4<f32>(c, 1.0);
}
