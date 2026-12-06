// Shader WGSL para fundo do mapa e tiles raster em coordenadas relativas à câmera (RTC).

struct CameraUniform {
    half_viewport_px: vec2<f32>,
    cos_sin_bearing: vec2<f32>,
    background_rgba: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> cam: CameraUniform;

@group(1) @binding(0)
var tile_tex: texture_2d<f32>;

@group(1) @binding(1)
var tile_sampler: sampler;

struct BgOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_bg(@builtin(vertex_index) vid: u32) -> BgOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    var out: BgOut;
    out.pos = vec4<f32>(corners[vid], 0.0, 1.0);
    return out;
}

@fragment
fn fs_bg() -> @location(0) vec4<f32> {
    return cam.background_rgba;
}

struct TileInstance {
    @location(0) rel_min_px: vec2<f32>,
    @location(1) rel_max_px: vec2<f32>,
    @location(2) uv_rect: vec4<f32>,
    @location(3) opacity: f32,
};

struct TileOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
};

@vertex
fn vs_tile(@builtin(vertex_index) vid: u32, inst: TileInstance) -> TileOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let c = corners[vid];
    let world_px = mix(inst.rel_min_px, inst.rel_max_px, c);

    let cos_b = cam.cos_sin_bearing.x;
    let sin_b = cam.cos_sin_bearing.y;
    let sx = world_px.x * cos_b - world_px.y * sin_b;
    let sy = world_px.x * sin_b + world_px.y * cos_b;

    let ndc = vec2<f32>(
        sx / cam.half_viewport_px.x,
        -sy / cam.half_viewport_px.y,
    );

    var out: TileOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = mix(inst.uv_rect.xy, inst.uv_rect.zw, c);
    out.opacity = inst.opacity;
    return out;
}

@fragment
fn fs_tile(in: TileOut) -> @location(0) vec4<f32> {
    let color = textureSample(tile_tex, tile_sampler, in.uv);
    return vec4<f32>(color.rgb, color.a * in.opacity);
}
