// Phosphor persistence: bright pixels fade out instead of vanishing.
@group(0) @binding(0) var cur: texture_2d<f32>;
@group(0) @binding(1) var prev: texture_2d<f32>;
@group(0) @binding(2) var<uniform> p: vec4<f32>; // x = decay factor this frame

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(in.pos.xy);
    let c = textureLoad(cur, px, 0);
    let h = textureLoad(prev, px, 0);
    return vec4<f32>(max(c.rgb, h.rgb * p.x), 1.0);
}
