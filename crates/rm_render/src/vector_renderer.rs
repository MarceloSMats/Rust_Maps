//! Renderizador `wgpu` para camadas vetoriais (polígonos `lyon`, linhas em tela e pontos SDF).

use crate::camera::{Camera, Camera2D, TILE_SIZE_PX};
use bytemuck::{Pod, Zeroable};
use geo_types::{Coord, Geometry, LineString, Polygon};
use lyon_tessellation::path::Path;
use lyon_tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers};
use rayon::prelude::*;
use rm_core::{Feature, FeatureId, LayerId, VectorLayer};
use rm_crs::{LonLat, mercator};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use wgpu::util::DeviceExt;

const PARALLEL_TESS_THRESHOLD: usize = 1024;
const PARALLEL_TESS_CHUNK: usize = 1024;

/// Estatísticas da tesselação em CPU para benchmarks e verificação de orçamento.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TessellationStats {
    pub poly_vertices: usize,
    pub poly_indices: usize,
    pub line_instances: usize,
    pub point_instances: usize,
}

const HIGHLIGHT_STROKE: [f32; 4] = [0.98, 0.75, 0.14, 1.0];
const HIGHLIGHT_FILL: [f32; 4] = [0.98, 0.75, 0.14, 0.35];
const HIGHLIGHT_POINT_STROKE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// Snapshot leve das camadas vetoriais para sincronização com a GPU.
#[derive(Debug, Clone)]
pub struct VectorScene {
    pub camera: Camera2D,
    pub visible_layers: Vec<(LayerId, f32)>,
    pub selected: Vec<(LayerId, FeatureId)>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    half_viewport_px: [f32; 2],
    cos_sin_bearing: [f32; 2],
    _pad: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    anchor_offset_px: [f32; 2],
    world_px: f32,
    opacity: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PolyVertex {
    rel_unit: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct LineInstance {
    a_rel_unit: [f32; 2],
    b_rel_unit: [f32; 2],
    color: [f32; 4],
    width_px: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointInstance {
    pos_rel_unit: [f32; 2],
    fill_color: [f32; 4],
    stroke_color: [f32; 4],
    radius_px: f32,
}

struct GpuMeshBuffers {
    anchor_unit: (f64, f64),
    layer_uniform: wgpu::Buffer,
    layer_bind_group: wgpu::BindGroup,
    poly_vbuf: Option<wgpu::Buffer>,
    poly_ibuf: Option<wgpu::Buffer>,
    poly_index_count: u32,
    line_ibuf: Option<wgpu::Buffer>,
    line_count: u32,
    point_ibuf: Option<wgpu::Buffer>,
    point_count: u32,
    gpu_bytes: u64,
}

struct GpuVectorLayer {
    revision: u64,
    mesh: GpuMeshBuffers,
}

/// Renderizador vetorial `wgpu` com cache de geometrias tesseladas por revisão da camada.
pub struct VectorRenderer {
    poly_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    point_pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    layer_bgl: wgpu::BindGroupLayout,
    gpu_layers: HashMap<LayerId, GpuVectorLayer>,
    draw_order: Vec<LayerId>,
    highlight_keys: Vec<(LayerId, FeatureId, u64)>,
    highlight_mesh: Option<GpuMeshBuffers>,
    draw_highlight: bool,
}

impl VectorRenderer {
    /// Cria os pipelines vetoriais compatíveis com `target_format`.
    #[must_use]
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rm_vector_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("vector.wgsl").into()),
        });

        let (camera_buffer, camera_bgl, camera_bind_group) = create_camera_resources(device);
        let layer_bgl = create_layer_bgl(device);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rm_vector_pipeline_layout"),
            bind_group_layouts: &[Some(&camera_bgl), Some(&layer_bgl)],
            immediate_size: 0,
        });

        let poly_pipeline = create_poly_pipeline(device, &shader, &layout, target_format);
        let line_pipeline = create_line_pipeline(device, &shader, &layout, target_format);
        let point_pipeline = create_point_pipeline(device, &shader, &layout, target_format);

        Self {
            poly_pipeline,
            line_pipeline,
            point_pipeline,
            camera_buffer,
            camera_bind_group,
            layer_bgl,
            gpu_layers: HashMap::new(),
            draw_order: Vec::new(),
            highlight_keys: Vec::new(),
            highlight_mesh: None,
            draw_highlight: false,
        }
    }

    /// Quantidade de camadas vetoriais atualmente em cache na GPU.
    #[must_use]
    pub fn cached_layer_count(&self) -> usize {
        self.gpu_layers.len()
    }

    /// Estimativa de bytes alocados nos buffers vetoriais da GPU.
    #[must_use]
    pub fn estimated_gpu_bytes(&self) -> u64 {
        let layers_bytes: u64 = self.gpu_layers.values().map(|l| l.mesh.gpu_bytes).sum();
        let highlight_bytes = self.highlight_mesh.as_ref().map_or(0, |m| m.gpu_bytes);
        layers_bytes + highlight_bytes
    }

    /// Sincroniza camadas modificadas, atualiza uniforms da câmera e prepara a ordem de desenho.
    #[allow(clippy::cast_possible_truncation)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layers: &HashMap<LayerId, Arc<VectorLayer>>,
        scene: &VectorScene,
    ) {
        let _span =
            tracing::debug_span!("vector_prepare", visible = scene.visible_layers.len()).entered();
        // Remove camadas excluídas do cache da GPU sem alocar conjunto auxiliar.
        self.gpu_layers.retain(|id, _| layers.contains_key(id));

        let [vp_w, vp_h] = scene.camera.viewport_size_px();
        let (sin_b, cos_b) = scene.camera.bearing_rad().sin_cos();
        let cam_uniform = CameraUniform {
            half_viewport_px: [(vp_w * 0.5).max(0.5), (vp_h * 0.5).max(0.5)],
            cos_sin_bearing: [cos_b as f32, sin_b as f32],
            _pad: [0.0; 4],
        };
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cam_uniform));

        let (center_u, center_v) = mercator::lonlat_to_unit(scene.camera.center);
        let world = mercator::world_size_px(scene.camera.zoom, TILE_SIZE_PX);

        self.draw_order.clear();
        for &(layer_id, opacity) in &scene.visible_layers {
            let Some(layer) = layers.get(&layer_id) else {
                continue;
            };
            let needs_rebuild = self
                .gpu_layers
                .get(&layer_id)
                .is_none_or(|cached| cached.revision != layer.revision);

            if needs_rebuild {
                let mesh =
                    build_mesh_for_features(device, &self.layer_bgl, layer, &layer.features, false);
                self.gpu_layers.insert(
                    layer_id,
                    GpuVectorLayer {
                        revision: layer.revision,
                        mesh,
                    },
                );
            }

            if let Some(gpu_layer) = self.gpu_layers.get(&layer_id) {
                write_layer_uniform(
                    queue,
                    &gpu_layer.mesh,
                    (center_u, center_v),
                    world,
                    opacity.clamp(0.0, 1.0),
                );
                self.draw_order.push(layer_id);
            }
        }

        self.prepare_highlight(device, queue, layers, scene, (center_u, center_v), world);
    }

    fn prepare_highlight(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layers: &HashMap<LayerId, Arc<VectorLayer>>,
        scene: &VectorScene,
        center_unit: (f64, f64),
        world: f64,
    ) {
        let _span = tracing::debug_span!("vector_prepare_highlight").entered();
        self.draw_highlight = false;
        if scene.selected.is_empty() {
            self.highlight_keys.clear();
            self.highlight_mesh = None;
            return;
        }
        let mut target_keys = Vec::with_capacity(scene.selected.len());
        for (sel_layer, sel_feature) in &scene.selected {
            let Some(layer) = layers.get(sel_layer) else {
                continue;
            };
            if !scene.visible_layers.iter().any(|&(id, _)| id == *sel_layer) {
                continue;
            }
            target_keys.push((*sel_layer, *sel_feature, layer.revision));
        }

        if target_keys != self.highlight_keys {
            if target_keys.is_empty() {
                self.highlight_mesh = None;
                self.highlight_keys.clear();
            } else {
                // Agrupa IDs por camada para coleta em uma única varredura O(N).
                let mut by_layer: HashMap<LayerId, HashSet<FeatureId>> = HashMap::new();
                for &(lid, fid, _) in &target_keys {
                    by_layer.entry(lid).or_default().insert(fid);
                }
                let mut features_to_highlight: Vec<Feature> = Vec::with_capacity(target_keys.len());
                let mut first_layer: Option<&VectorLayer> = None;
                for (lid, fids) in &by_layer {
                    if let Some(layer) = layers.get(lid) {
                        if first_layer.is_none() {
                            first_layer = Some(layer);
                        }
                        for feat in &layer.features {
                            if fids.contains(&feat.id) && layer.is_feature_visible(feat) {
                                features_to_highlight.push(feat.clone());
                            }
                        }
                    }
                }
                if let (Some(base_layer), false) = (first_layer, features_to_highlight.is_empty()) {
                    self.highlight_mesh = Some(build_mesh_for_features(
                        device,
                        &self.layer_bgl,
                        base_layer,
                        &features_to_highlight,
                        true,
                    ));
                    self.highlight_keys = target_keys;
                } else {
                    self.highlight_mesh = None;
                    self.highlight_keys.clear();
                }
            }
        }

        if let Some(mesh) = &self.highlight_mesh {
            write_layer_uniform(queue, mesh, center_unit, world, 1.0);
            self.draw_highlight = true;
        }
    }

    /// Emite todos os comandos de desenho vetorial dentro de `render_pass`.
    pub fn paint(&self, render_pass: &mut wgpu::RenderPass<'_>) {
        for layer_id in &self.draw_order {
            if let Some(gpu_layer) = self.gpu_layers.get(layer_id) {
                self.draw_mesh(render_pass, &gpu_layer.mesh);
            }
        }
        if self.draw_highlight
            && let Some(mesh) = &self.highlight_mesh
        {
            self.draw_mesh(render_pass, mesh);
        }
    }

    fn draw_mesh(&self, render_pass: &mut wgpu::RenderPass<'_>, mesh: &GpuMeshBuffers) {
        if let (Some(vbuf), Some(ibuf)) = (&mesh.poly_vbuf, &mesh.poly_ibuf)
            && mesh.poly_index_count > 0
        {
            render_pass.set_pipeline(&self.poly_pipeline);
            render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
            render_pass.set_bind_group(1, &mesh.layer_bind_group, &[]);
            render_pass.set_vertex_buffer(0, vbuf.slice(..));
            render_pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..mesh.poly_index_count, 0, 0..1);
        }

        if let Some(ibuf) = &mesh.line_ibuf
            && mesh.line_count > 0
        {
            render_pass.set_pipeline(&self.line_pipeline);
            render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
            render_pass.set_bind_group(1, &mesh.layer_bind_group, &[]);
            render_pass.set_vertex_buffer(0, ibuf.slice(..));
            render_pass.draw(0..6, 0..mesh.line_count);
        }

        if let Some(ibuf) = &mesh.point_ibuf
            && mesh.point_count > 0
        {
            render_pass.set_pipeline(&self.point_pipeline);
            render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
            render_pass.set_bind_group(1, &mesh.layer_bind_group, &[]);
            render_pass.set_vertex_buffer(0, ibuf.slice(..));
            render_pass.draw(0..6, 0..mesh.point_count);
        }
    }

    /// Renderiza `scene` em uma textura offscreen `(width, height)` e retorna bytes RGBA (para testes).
    #[allow(clippy::too_many_arguments)]
    pub fn render_offscreen(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        layers: &HashMap<LayerId, Arc<VectorLayer>>,
        scene: &VectorScene,
        format: wgpu::TextureFormat,
    ) -> Vec<u8> {
        let width = width.max(1);
        let height = height.max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rm_vec_offscreen_tex"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        self.prepare(device, queue, layers, scene);

        let unpadded_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = unpadded_row.div_ceil(align) * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rm_vec_readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rm_vec_encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rm_vec_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.paint(&mut pass);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        if rx.recv().ok().and_then(Result::ok).is_none() {
            return Vec::new();
        }
        let Ok(mapped) = slice.get_mapped_range() else {
            return Vec::new();
        };
        let mut pixels = Vec::with_capacity((unpadded_row * height) as usize);
        for row in 0..height as usize {
            let start = row * (padded_row as usize);
            pixels.extend_from_slice(&mapped[start..start + (unpadded_row as usize)]);
        }
        drop(mapped);
        readback.unmap();
        pixels
    }
}

#[allow(clippy::cast_possible_truncation)]
fn write_layer_uniform(
    queue: &wgpu::Queue,
    mesh: &GpuMeshBuffers,
    center_unit: (f64, f64),
    world: f64,
    opacity: f32,
) {
    let uniform = LayerUniform {
        anchor_offset_px: [
            ((mesh.anchor_unit.0 - center_unit.0) * world) as f32,
            ((mesh.anchor_unit.1 - center_unit.1) * world) as f32,
        ],
        world_px: world as f32,
        opacity,
    };
    queue.write_buffer(&mesh.layer_uniform, 0, bytemuck::bytes_of(&uniform));
}

/// Executa somente a fase de tesselação/projeção em CPU de uma camada (útil para benchmarks e orçamento).
#[must_use]
pub fn tessellate_layer_cpu(layer: &VectorLayer) -> TessellationStats {
    let data = collect_mesh_data(layer, &layer.features, false);
    TessellationStats {
        poly_vertices: data.poly_buffers.vertices.len(),
        poly_indices: data.poly_buffers.indices.len(),
        line_instances: data.line_instances.len(),
        point_instances: data.point_instances.len(),
    }
}

struct CollectedMeshData {
    anchor: (f64, f64),
    poly_buffers: VertexBuffers<PolyVertex, u32>,
    line_instances: Vec<LineInstance>,
    point_instances: Vec<PointInstance>,
}

struct ChunkMeshData {
    poly_buffers: VertexBuffers<PolyVertex, u32>,
    line_instances: Vec<LineInstance>,
    point_instances: Vec<PointInstance>,
}

fn collect_mesh_chunk(
    layer: &VectorLayer,
    features: &[Feature],
    anchor: (f64, f64),
    highlight: bool,
) -> ChunkMeshData {
    let mut poly_buffers: VertexBuffers<PolyVertex, u32> = VertexBuffers::new();
    let mut line_instances: Vec<LineInstance> = Vec::new();
    let mut point_instances: Vec<PointInstance> = Vec::new();
    let mut tessellator = FillTessellator::new();
    let mut ring_buf: Vec<[f32; 2]> = Vec::with_capacity(64);

    for feat in features {
        if !highlight && !layer.is_feature_visible(feat) {
            continue;
        }
        let mut style = layer.resolve_feature_style(feat);
        if highlight {
            style.stroke_width_px = (style.stroke_width_px + 2.0).max(4.0);
            style.point_radius_px = (style.point_radius_px + 2.5).max(8.5);
        }
        let (fill_c, stroke_c, pt_c, pt_stroke) = if highlight {
            (
                HIGHLIGHT_FILL,
                HIGHLIGHT_STROKE,
                HIGHLIGHT_STROKE,
                HIGHLIGHT_POINT_STROKE,
            )
        } else {
            (
                style.fill_color.to_normalized_f32(),
                style.stroke_color.to_normalized_f32(),
                style.point_color.to_normalized_f32(),
                style.point_stroke_color.to_normalized_f32(),
            )
        };

        append_geometry(
            &feat.geometry,
            anchor,
            fill_c,
            stroke_c,
            style.stroke_width_px,
            pt_c,
            pt_stroke,
            style.point_radius_px,
            &mut tessellator,
            &mut ring_buf,
            &mut poly_buffers,
            &mut line_instances,
            &mut point_instances,
        );
    }

    ChunkMeshData {
        poly_buffers,
        line_instances,
        point_instances,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn collect_mesh_data(
    layer: &VectorLayer,
    features: &[Feature],
    highlight: bool,
) -> CollectedMeshData {
    let _span = tracing::debug_span!(
        "collect_mesh_data",
        features = features.len(),
        parallel = features.len() >= PARALLEL_TESS_THRESHOLD
    )
    .entered();
    let anchor = compute_anchor_unit(layer, features, highlight);

    if features.len() < PARALLEL_TESS_THRESHOLD {
        let chunk = collect_mesh_chunk(layer, features, anchor, highlight);
        return CollectedMeshData {
            anchor,
            poly_buffers: chunk.poly_buffers,
            line_instances: chunk.line_instances,
            point_instances: chunk.point_instances,
        };
    }

    let chunks: Vec<ChunkMeshData> = features
        .par_chunks(PARALLEL_TESS_CHUNK)
        .map(|slice| collect_mesh_chunk(layer, slice, anchor, highlight))
        .collect();

    let total_verts: usize = chunks.iter().map(|c| c.poly_buffers.vertices.len()).sum();
    let total_indices: usize = chunks.iter().map(|c| c.poly_buffers.indices.len()).sum();
    let total_lines: usize = chunks.iter().map(|c| c.line_instances.len()).sum();
    let total_points: usize = chunks.iter().map(|c| c.point_instances.len()).sum();

    let mut poly_buffers: VertexBuffers<PolyVertex, u32> =
        VertexBuffers::with_capacity(total_verts, total_indices);
    let mut line_instances = Vec::with_capacity(total_lines);
    let mut point_instances = Vec::with_capacity(total_points);

    for chunk in chunks {
        let base_vertex = poly_buffers.vertices.len() as u32;
        poly_buffers
            .vertices
            .extend_from_slice(&chunk.poly_buffers.vertices);
        poly_buffers.indices.extend(
            chunk
                .poly_buffers
                .indices
                .iter()
                .map(|&idx| idx + base_vertex),
        );
        line_instances.extend_from_slice(&chunk.line_instances);
        point_instances.extend_from_slice(&chunk.point_instances);
    }

    CollectedMeshData {
        anchor,
        poly_buffers,
        line_instances,
        point_instances,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn build_mesh_for_features(
    device: &wgpu::Device,
    layer_bgl: &wgpu::BindGroupLayout,
    layer: &VectorLayer,
    features: &[Feature],
    highlight: bool,
) -> GpuMeshBuffers {
    let CollectedMeshData {
        anchor,
        poly_buffers,
        line_instances,
        point_instances,
    } = collect_mesh_data(layer, features, highlight);

    let poly_vert_bytes = (poly_buffers.vertices.len() * std::mem::size_of::<PolyVertex>()) as u64;
    let poly_idx_bytes = (poly_buffers.indices.len() * std::mem::size_of::<u32>()) as u64;
    let line_inst_bytes = (line_instances.len() * std::mem::size_of::<LineInstance>()) as u64;
    let point_inst_bytes = (point_instances.len() * std::mem::size_of::<PointInstance>()) as u64;
    let uniform_bytes = std::mem::size_of::<LayerUniform>() as u64;

    let poly_vertices = (!poly_buffers.vertices.is_empty()).then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rm_poly_vbuf"),
            contents: bytemuck::cast_slice(&poly_buffers.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        })
    });
    let poly_indices = (!poly_buffers.indices.is_empty()).then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rm_poly_ibuf"),
            contents: bytemuck::cast_slice(&poly_buffers.indices),
            usage: wgpu::BufferUsages::INDEX,
        })
    });
    let line_ibuf = (!line_instances.is_empty()).then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rm_line_ibuf"),
            contents: bytemuck::cast_slice(&line_instances),
            usage: wgpu::BufferUsages::VERTEX,
        })
    });
    let point_ibuf = (!point_instances.is_empty()).then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("rm_point_ibuf"),
            contents: bytemuck::cast_slice(&point_instances),
            usage: wgpu::BufferUsages::VERTEX,
        })
    });

    let layer_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("rm_layer_uniform"),
        contents: bytemuck::bytes_of(&LayerUniform {
            anchor_offset_px: [0.0, 0.0],
            world_px: 256.0,
            opacity: 1.0,
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let layer_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rm_layer_bg"),
        layout: layer_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: layer_uniform.as_entire_binding(),
        }],
    });

    GpuMeshBuffers {
        anchor_unit: anchor,
        layer_uniform,
        layer_bind_group,
        poly_vbuf: poly_vertices,
        poly_ibuf: poly_indices,
        poly_index_count: poly_buffers.indices.len() as u32,
        line_ibuf,
        line_count: line_instances.len() as u32,
        point_ibuf,
        point_count: point_instances.len() as u32,
        gpu_bytes: poly_vert_bytes
            + poly_idx_bytes
            + line_inst_bytes
            + point_inst_bytes
            + uniform_bytes,
    }
}

#[allow(clippy::too_many_arguments)]
fn append_geometry(
    geom: &Geometry<f64>,
    anchor: (f64, f64),
    fill_color: [f32; 4],
    stroke_color: [f32; 4],
    stroke_width_px: f32,
    point_color: [f32; 4],
    point_stroke: [f32; 4],
    point_radius_px: f32,
    tess: &mut FillTessellator,
    ring_buf: &mut Vec<[f32; 2]>,
    poly_buffers: &mut VertexBuffers<PolyVertex, u32>,
    lines: &mut Vec<LineInstance>,
    points: &mut Vec<PointInstance>,
) {
    match geom {
        Geometry::Point(p) => points.push(PointInstance {
            pos_rel_unit: coord_to_rel_unit(p.0, anchor),
            fill_color: point_color,
            stroke_color: point_stroke,
            radius_px: point_radius_px,
        }),
        Geometry::MultiPoint(mp) => {
            for p in &mp.0 {
                points.push(PointInstance {
                    pos_rel_unit: coord_to_rel_unit(p.0, anchor),
                    fill_color: point_color,
                    stroke_color: point_stroke,
                    radius_px: point_radius_px,
                });
            }
        }
        Geometry::Line(l) => lines.push(LineInstance {
            a_rel_unit: coord_to_rel_unit(l.start, anchor),
            b_rel_unit: coord_to_rel_unit(l.end, anchor),
            color: stroke_color,
            width_px: stroke_width_px,
        }),
        Geometry::LineString(ls) => {
            append_linestring(ls, anchor, stroke_color, stroke_width_px, lines);
        }
        Geometry::MultiLineString(mls) => {
            for ls in &mls.0 {
                append_linestring(ls, anchor, stroke_color, stroke_width_px, lines);
            }
        }
        Geometry::Polygon(poly) => append_polygon(
            poly,
            anchor,
            fill_color,
            stroke_color,
            stroke_width_px,
            tess,
            ring_buf,
            poly_buffers,
            lines,
        ),
        Geometry::MultiPolygon(mp) => {
            for poly in &mp.0 {
                append_polygon(
                    poly,
                    anchor,
                    fill_color,
                    stroke_color,
                    stroke_width_px,
                    tess,
                    ring_buf,
                    poly_buffers,
                    lines,
                );
            }
        }
        Geometry::Rect(r) => append_polygon(
            &r.to_polygon(),
            anchor,
            fill_color,
            stroke_color,
            stroke_width_px,
            tess,
            ring_buf,
            poly_buffers,
            lines,
        ),
        Geometry::Triangle(t) => append_polygon(
            &t.to_polygon(),
            anchor,
            fill_color,
            stroke_color,
            stroke_width_px,
            tess,
            ring_buf,
            poly_buffers,
            lines,
        ),
        Geometry::GeometryCollection(gc) => {
            for sub in &gc.0 {
                append_geometry(
                    sub,
                    anchor,
                    fill_color,
                    stroke_color,
                    stroke_width_px,
                    point_color,
                    point_stroke,
                    point_radius_px,
                    tess,
                    ring_buf,
                    poly_buffers,
                    lines,
                    points,
                );
            }
        }
    }
}

fn append_linestring(
    ls: &LineString<f64>,
    anchor: (f64, f64),
    color: [f32; 4],
    width_px: f32,
    lines: &mut Vec<LineInstance>,
) {
    let Some(&first) = ls.0.first() else {
        return;
    };
    let mut prev = coord_to_rel_unit(first, anchor);
    for &c in ls.0.iter().skip(1) {
        let cur = coord_to_rel_unit(c, anchor);
        lines.push(LineInstance {
            a_rel_unit: prev,
            b_rel_unit: cur,
            color,
            width_px,
        });
        prev = cur;
    }
}

#[allow(clippy::too_many_arguments)]
fn append_polygon(
    poly: &Polygon<f64>,
    anchor: (f64, f64),
    fill_color: [f32; 4],
    stroke_color: [f32; 4],
    stroke_width_px: f32,
    tess: &mut FillTessellator,
    ring_buf: &mut Vec<[f32; 2]>,
    poly_buffers: &mut VertexBuffers<PolyVertex, u32>,
    lines: &mut Vec<LineInstance>,
) {
    let mut builder = Path::builder();
    project_ring_into(poly.exterior(), anchor, ring_buf);
    add_projected_ring_to_path(&mut builder, ring_buf);
    append_projected_ring_lines(ring_buf, stroke_color, stroke_width_px, lines);

    for hole in poly.interiors() {
        project_ring_into(hole, anchor, ring_buf);
        add_projected_ring_to_path(&mut builder, ring_buf);
        append_projected_ring_lines(ring_buf, stroke_color, stroke_width_px, lines);
    }

    let path = builder.build();
    let _ = tess.tessellate_path(
        &path,
        &FillOptions::tolerance(1e-7),
        &mut BuffersBuilder::new(poly_buffers, |vertex: FillVertex<'_>| PolyVertex {
            rel_unit: vertex.position().to_array(),
            color: fill_color,
        }),
    );
}

fn project_ring_into(ring: &LineString<f64>, anchor: (f64, f64), out: &mut Vec<[f32; 2]>) {
    out.clear();
    out.reserve(ring.0.len());
    for &c in &ring.0 {
        out.push(coord_to_rel_unit(c, anchor));
    }
}

fn add_projected_ring_to_path(
    builder: &mut lyon_tessellation::path::path::Builder,
    pts: &[[f32; 2]],
) {
    let Some((&first, rest)) = pts.split_first() else {
        return;
    };
    builder.begin(lyon_tessellation::geom::point(first[0], first[1]));
    let body = if rest.last().is_some_and(|&last| {
        [last[0].to_bits(), last[1].to_bits()] == [first[0].to_bits(), first[1].to_bits()]
    }) {
        &rest[..rest.len() - 1]
    } else {
        rest
    };
    for &p in body {
        builder.line_to(lyon_tessellation::geom::point(p[0], p[1]));
    }
    builder.close();
}

fn append_projected_ring_lines(
    pts: &[[f32; 2]],
    color: [f32; 4],
    width_px: f32,
    lines: &mut Vec<LineInstance>,
) {
    for seg in pts.windows(2) {
        lines.push(LineInstance {
            a_rel_unit: seg[0],
            b_rel_unit: seg[1],
            color,
            width_px,
        });
    }
}

#[allow(clippy::cast_possible_truncation)]
fn coord_to_rel_unit(c: Coord<f64>, anchor: (f64, f64)) -> [f32; 2] {
    let (u, v) = mercator::lonlat_to_unit(LonLat::new(c.x, c.y));
    [(u - anchor.0) as f32, (v - anchor.1) as f32]
}

fn compute_anchor_unit(layer: &VectorLayer, features: &[Feature], highlight: bool) -> (f64, f64) {
    for feat in features {
        if !highlight && !layer.is_feature_visible(feat) {
            continue;
        }
        if let Some(c) = first_coord(&feat.geometry) {
            return mercator::lonlat_to_unit(LonLat::new(c.x, c.y));
        }
    }
    (0.5, 0.5)
}

fn first_coord(geom: &Geometry<f64>) -> Option<Coord<f64>> {
    match geom {
        Geometry::Point(p) => Some(p.0),
        Geometry::Line(l) => Some(l.start),
        Geometry::LineString(ls) => ls.0.first().copied(),
        Geometry::Polygon(p) => p.exterior().0.first().copied(),
        Geometry::Rect(r) => Some(r.min()),
        Geometry::Triangle(t) => Some(t.v1()),
        Geometry::MultiPoint(mp) => mp.0.first().map(|p| p.0),
        Geometry::MultiLineString(mls) => mls.0.first().and_then(|ls| ls.0.first().copied()),
        Geometry::MultiPolygon(mp) => mp.0.first().and_then(|p| p.exterior().0.first().copied()),
        Geometry::GeometryCollection(gc) => gc.0.iter().find_map(first_coord),
    }
}

fn create_camera_resources(
    device: &wgpu::Device,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("rm_vec_camera_uniform"),
        contents: bytemuck::bytes_of(&CameraUniform {
            half_viewport_px: [640.0, 400.0],
            cos_sin_bearing: [1.0, 0.0],
            _pad: [0.0; 4],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("rm_vec_camera_bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rm_vec_camera_bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    });
    (buffer, bgl, bind_group)
}

fn create_layer_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("rm_vec_layer_bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn create_poly_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rm_poly_pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_poly"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<PolyVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_poly"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_line_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let attrs =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rm_line_pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_line"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<LineInstance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_line"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_point_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let attrs =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4, 2 => Float32x4, 3 => Float32];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rm_point_pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_point"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<PointInstance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_point"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_core::WorkspaceState;

    #[test]
    fn renderiza_vetores_offscreen_em_wgpu() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            return;
        };
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        else {
            return;
        };

        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = VectorRenderer::new(&device, format);

        let layer = WorkspaceState::create_sample_layer("Teste Vetor", 0);
        let layer_id = layer.id;
        let mut layers = HashMap::new();
        layers.insert(layer_id, Arc::new(layer));

        let mut cam = Camera2D::default();
        cam.center = LonLat::new(-47.895, -15.798);
        cam.zoom = 12.5;
        cam.set_viewport_size(256.0, 256.0);

        let scene = VectorScene {
            camera: cam,
            visible_layers: vec![(layer_id, 1.0)],
            selected: vec![],
        };

        let pixels = renderer.render_offscreen(&device, &queue, 256, 256, &layers, &scene, format);
        assert_eq!(pixels.len(), 256 * 256 * 4);
        // Deve haver pixels não pretos (polígono/linha/ponto desenhados sobre fundo preto).
        let non_black = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 10 || px[1] > 10 || px[2] > 10)
            .count();
        assert!(non_black > 100, "poucos pixels desenhados: {non_black}");
    }

    #[test]
    fn camada_categorizada_gera_vertices_e_instancias_com_cores_distintas() {
        use geo_types::{Point, coord};
        use rm_core::{AttrValue, LayerStyle, Symbology, classify_categorized};

        let mut layer = VectorLayer::new_empty("Categorizada", LayerStyle::preset_for_index(0));

        let mut p1 = Feature::new("Ponto A", Geometry::Point(Point::new(-47.90, -15.80)));
        p1.attributes
            .insert("classe".to_owned(), AttrValue::Text("A".to_owned()));

        let mut p2 = Feature::new("Ponto B", Geometry::Point(Point::new(-47.89, -15.80)));
        p2.attributes
            .insert("classe".to_owned(), AttrValue::Text("B".to_owned()));

        let mut p3 = Feature::new(
            "Ponto Override",
            Geometry::Point(Point::new(-47.88, -15.80)),
        );
        p3.attributes
            .insert("classe".to_owned(), AttrValue::Text("A".to_owned()));
        let override_style = LayerStyle::preset_for_index(4);
        p3.style_override = Some(override_style);

        let mut poly_a = Feature::new(
            "Poly A",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.91, y: -15.81 },
                    coord! { x: -47.90, y: -15.81 },
                    coord! { x: -47.90, y: -15.82 },
                    coord! { x: -47.91, y: -15.82 },
                    coord! { x: -47.91, y: -15.81 },
                ]),
                vec![],
            )),
        );
        poly_a
            .attributes
            .insert("classe".to_owned(), AttrValue::Text("A".to_owned()));

        let mut poly_b = Feature::new(
            "Poly B",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.89, y: -15.81 },
                    coord! { x: -47.88, y: -15.81 },
                    coord! { x: -47.88, y: -15.82 },
                    coord! { x: -47.89, y: -15.82 },
                    coord! { x: -47.89, y: -15.81 },
                ]),
                vec![],
            )),
        );
        poly_b
            .attributes
            .insert("classe".to_owned(), AttrValue::Text("B".to_owned()));

        layer.features = vec![p1, p2, p3, poly_a, poly_b];
        let rules = classify_categorized(&layer, "classe");
        assert_eq!(rules.len(), 2);
        layer.symbology = Symbology::Categorized {
            field: "classe".to_owned(),
            categories: rules.clone(),
            default_style: layer.style,
        };

        let mesh_data = collect_mesh_data(&layer, &layer.features, false);
        assert_eq!(mesh_data.point_instances.len(), 3);
        assert_ne!(
            mesh_data.point_instances[0].fill_color,
            mesh_data.point_instances[1].fill_color
        );
        assert_eq!(
            mesh_data.point_instances[0].fill_color,
            rules[0].style.point_color.to_normalized_f32()
        );
        assert_eq!(
            mesh_data.point_instances[1].fill_color,
            rules[1].style.point_color.to_normalized_f32()
        );
        assert_eq!(
            mesh_data.point_instances[2].fill_color,
            override_style.point_color.to_normalized_f32()
        );

        let poly_colors: Vec<[f32; 4]> = mesh_data
            .poly_buffers
            .vertices
            .iter()
            .map(|v| v.color)
            .collect();
        assert!(poly_colors.contains(&rules[0].style.fill_color.to_normalized_f32()));
        assert!(poly_colors.contains(&rules[1].style.fill_color.to_normalized_f32()));
        assert_eq!(mesh_data.line_instances.len(), 8);
        assert_ne!(
            mesh_data.line_instances[0].color,
            mesh_data.line_instances[4].color
        );
    }

    #[test]
    fn tesselacao_paralela_gera_vertices_e_linhas_exatos() {
        use geo_types::coord;
        use rm_core::LayerStyle;

        let mut layer = VectorLayer::new_empty("Paralelo1200", LayerStyle::preset_for_index(0));
        for i in 0..1200usize {
            let offset = f64::from(u32::try_from(i % 40).unwrap_or(0)) * 0.01;
            let row = f64::from(u32::try_from(i / 40).unwrap_or(0)) * 0.01;
            let x0 = -48.0 + offset;
            let y0 = -16.0 + row;
            let x1 = x0 + 0.008;
            let y1 = y0 + 0.008;
            layer.features.push(Feature::new(
                format!("P{i}"),
                Geometry::Polygon(Polygon::new(
                    LineString::from(vec![
                        coord! { x: x0, y: y0 },
                        coord! { x: x1, y: y0 },
                        coord! { x: x1, y: y1 },
                        coord! { x: x0, y: y1 },
                        coord! { x: x0, y: y0 },
                    ]),
                    vec![],
                )),
            ));
        }
        let stats = tessellate_layer_cpu(&layer);
        assert_eq!(stats.poly_vertices, 4 * 1200);
        assert_eq!(stats.poly_indices, 6 * 1200);
        assert_eq!(stats.line_instances, 4 * 1200);
    }

    #[test]
    fn classes_ocultas_nao_geram_vertices_nem_instancias() {
        use geo_types::{Point, coord};
        use rm_core::{
            AttrValue, CategoryRule, ClassificationMethod, ColorRamp, GraduatedClass, LayerStyle,
            Symbology,
        };

        let mut layer = VectorLayer::new_empty("Ocultas", LayerStyle::preset_for_index(0));
        let mut pt_vis = Feature::new("Vis", Geometry::Point(Point::new(-47.90, -15.80)));
        pt_vis
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("A".to_owned()));
        pt_vis
            .attributes
            .insert("val".to_owned(), AttrValue::Float(10.0));

        let mut poly_hid = Feature::new(
            "Hid",
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: -47.91, y: -15.81 },
                    coord! { x: -47.90, y: -15.81 },
                    coord! { x: -47.90, y: -15.82 },
                    coord! { x: -47.91, y: -15.82 },
                    coord! { x: -47.91, y: -15.81 },
                ]),
                vec![],
            )),
        );
        poly_hid
            .attributes
            .insert("cat".to_owned(), AttrValue::Text("B".to_owned()));
        poly_hid
            .attributes
            .insert("val".to_owned(), AttrValue::Float(50.0));

        layer.features = vec![pt_vis, poly_hid];

        // Categorized: B oculta -> 0 vértices/linhas de polígono, 1 ponto visível
        layer.symbology = Symbology::Categorized {
            field: "cat".to_owned(),
            categories: vec![
                CategoryRule {
                    value: "A".to_owned(),
                    label: "A".to_owned(),
                    style: layer.style,
                    visible: true,
                },
                CategoryRule {
                    value: "B".to_owned(),
                    label: "B".to_owned(),
                    style: layer.style,
                    visible: false,
                },
            ],
            default_style: layer.style,
        };
        let stats_cat = tessellate_layer_cpu(&layer);
        assert_eq!(stats_cat.poly_vertices, 0);
        assert_eq!(stats_cat.poly_indices, 0);
        assert_eq!(stats_cat.line_instances, 0);
        assert_eq!(stats_cat.point_instances, 1);

        // Todas ocultas -> tudo 0
        if let Symbology::Categorized { categories, .. } = &mut layer.symbology {
            categories[0].visible = false;
        }
        assert_eq!(tessellate_layer_cpu(&layer), TessellationStats::default());

        // Graduated: todas faixas ocultas -> tudo 0
        layer.symbology = Symbology::Graduated {
            field: "val".to_owned(),
            method: ClassificationMethod::EqualInterval,
            ramp: ColorRamp::Viridis,
            classes: vec![GraduatedClass {
                min: 0.0,
                max: 100.0,
                label: "0 – 100".to_owned(),
                style: layer.style,
                visible: false,
            }],
            default_style: layer.style,
        };
        assert_eq!(tessellate_layer_cpu(&layer), TessellationStats::default());
    }
}
