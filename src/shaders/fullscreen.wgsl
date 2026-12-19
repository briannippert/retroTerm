// Shared fullscreen-triangle vertex stage for the post-processing passes.
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

fn fullscreen(i: u32) -> VsOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    return fullscreen(i);
}
