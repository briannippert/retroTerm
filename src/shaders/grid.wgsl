// Draws terminal cells: solid quads (kind 0) and atlas glyphs (kind 1).
struct Globals {
    // screen width/height in px, unused, unused
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct Inst {
    @location(0) rect: vec4<f32>,   // x, y, w, h in px
    @location(1) uv: vec4<f32>,     // atlas px x0, y0, x1, y1
    @location(2) color: vec4<f32>,
    @location(3) kind: f32,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) kind: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let px = inst.rect.xy + corner * inst.rect.zw;
    let ndc = px / g.screen.xy * 2.0 - 1.0;
    var o: VsOut;
    o.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    o.uv = mix(inst.uv.xy, inst.uv.zw, corner);
    o.color = inst.color;
    o.kind = inst.kind;
    return o;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let texel = textureLoad(atlas, vec2<i32>(floor(in.uv)), 0).r;
    let a = select(1.0, texel, in.kind > 0.5);
    return vec4<f32>(in.color.rgb, in.color.a * a);
}
