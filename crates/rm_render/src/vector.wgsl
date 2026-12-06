// Shaders WGSL para polígonos tesselados, linhas extrudadas em tela e pontos SDF (RTC).

struct CameraUniform {
    half_viewport_px: vec2<f32>,
    cos_sin_bearing: vec2<f32>,
    _pad: vec4<f32>,
};

struct LayerUniform {
    anchor_offset_px: vec2<f32>,
    world_px: f32,
    opacity: f32,
};

@group(0) @binding(0)
var<uniform> cam: CameraUniform;

@group(1) @binding(0)
var<uniform> layer: LayerUniform;

fn unit_to_screen_px(rel_unit: vec2<f32>) -> vec2<f32> {
    let world_rel_px = layer.anchor_offset_px + rel_unit * layer.world_px;
    let cos_b = cam.cos_sin_bearing.x;
    let sin_b = cam.cos_sin_bearing.y;
    return vec2<f32>(
        world_rel_px.x * cos_b - world_rel_px.y * sin_b,
        world_rel_px.x * sin_b + world_rel_px.y * cos_b,
    );
}

fn screen_px_to_ndc(screen_px: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        screen_px.x / cam.half_viewport_px.x,
        -screen_px.y / cam.half_viewport_px.y,
        0.0,
        1.0,
    );
}

// --- Polígonos ---

struct PolyIn {
    @location(0) rel_unit: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct PolyOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_poly(in: PolyIn) -> PolyOut {
    var out: PolyOut;
    let screen_px = unit_to_screen_px(in.rel_unit);
    out.pos = screen_px_to_ndc(screen_px);
    out.color = vec4<f32>(in.color.rgb, in.color.a * layer.opacity);
    return out;
}

@fragment
fn fs_poly(in: PolyOut) -> @location(0) vec4<f32> {
    return in.color;
}

// --- Linhas extrudadas em espaço de tela ---

struct LineInst {
    @location(0) a_rel_unit: vec2<f32>,
    @location(1) b_rel_unit: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) width_px: f32,
};

@vertex
fn vs_line(@builtin(vertex_index) vid: u32, inst: LineInst) -> PolyOut {
    let sa = unit_to_screen_px(inst.a_rel_unit);
    let sb = unit_to_screen_px(inst.b_rel_unit);
    let dir = sb - sa;
    let len = length(dir);

    var out: PolyOut;
    if len < 0.0001 {
        out.pos = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        out.color = vec4<f32>(0.0);
        return out;
    }

    let tangent = dir / len;
    let normal = vec2<f32>(-tangent.y, tangent.x);

    // (t ao longo do segmento [0..1], s transversal [-1..+1])
    var t_lut = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    var s_lut = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    let t = t_lut[vid];
    let s = s_lut[vid];

    let screen_px = mix(sa, sb, t) + normal * (s * 0.5 * inst.width_px);
    out.pos = screen_px_to_ndc(screen_px);
    out.color = vec4<f32>(inst.color.rgb, inst.color.a * layer.opacity);
    return out;
}

@fragment
fn fs_line(in: PolyOut) -> @location(0) vec4<f32> {
    return in.color;
}

// --- Pontos SDF circulares ---

struct PointInst {
    @location(0) pos_rel_unit: vec2<f32>,
    @location(1) fill_color: vec4<f32>,
    @location(2) stroke_color: vec4<f32>,
    @location(3) radius_px: f32,
};

struct PointOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) fill_color: vec4<f32>,
    @location(2) stroke_color: vec4<f32>,
    @location(3) radius_px: f32,
};

@vertex
fn vs_point(@builtin(vertex_index) vid: u32, inst: PointInst) -> PointOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vid];
    let outer = inst.radius_px + 2.0;
    let center_px = unit_to_screen_px(inst.pos_rel_unit);
    let local_px = corner * outer;

    var out: PointOut;
    out.pos = screen_px_to_ndc(center_px + local_px);
    out.local_px = local_px;
    out.fill_color = vec4<f32>(inst.fill_color.rgb, inst.fill_color.a * layer.opacity);
    out.stroke_color = vec4<f32>(inst.stroke_color.rgb, inst.stroke_color.a * layer.opacity);
    out.radius_px = inst.radius_px;
    return out;
}

@fragment
fn fs_point(in: PointOut) -> @location(0) vec4<f32> {
    let dist = length(in.local_px);
    let stroke_outer = in.radius_px + 1.25;
    let stroke_inner = max(in.radius_px - 0.75, 0.5);

    let alpha_outer = 1.0 - smoothstep(stroke_outer - 1.0, stroke_outer + 0.5, dist);
    if alpha_outer <= 0.001 {
        discard;
    }

    let border_mix = smoothstep(stroke_inner - 0.6, stroke_inner + 0.6, dist);
    let rgb = mix(in.fill_color.rgb, in.stroke_color.rgb, border_mix);
    let base_a = mix(in.fill_color.a, in.stroke_color.a, border_mix);
    return vec4<f32>(rgb, base_a * alpha_outer);
}
