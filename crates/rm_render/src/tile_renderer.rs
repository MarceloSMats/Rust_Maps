//! Renderizador `wgpu` para camadas de tiles raster com cache LRU na GPU e fallback de ancestrais.

use crate::camera::{Camera, Camera2D, TILE_SIZE_PX};
use bytemuck::{Pod, Zeroable};
use rm_crs::{TileCoord, mercator};
use std::collections::HashMap;
use wgpu::util::DeviceExt;

const DEFAULT_GPU_CACHE_CAPACITY: usize = 256;

/// Chave única de um tile na GPU.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GpuTileKey {
    pub source_id: String,
    pub coord: TileCoord,
}

/// Dados decodificados de um tile prontos para envio à GPU.
#[derive(Debug, Clone)]
pub struct DecodedTileUpload {
    pub source_id: String,
    pub coord: TileCoord,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Especificação de desenho de uma camada de tiles no frame atual.
#[derive(Debug, Clone)]
pub struct LayerDrawSpec {
    pub source_id: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub opacity: f32,
}

/// Descrição completa da cena de mapa para um frame.
#[derive(Debug, Clone)]
pub struct FrameScene {
    pub camera: Camera2D,
    pub background_rgba: [f32; 4],
    pub layers: Vec<LayerDrawSpec>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    half_viewport_px: [f32; 2],
    cos_sin_bearing: [f32; 2],
    background_rgba: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct QuadInstance {
    rel_min_px: [f32; 2],
    rel_max_px: [f32; 2],
    uv_rect: [f32; 4],
    opacity: f32,
}

struct CachedGpuTile {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    last_used_tick: u64,
    byte_size: u64,
}

struct PlannedDraw {
    key: GpuTileKey,
}

/// Renderizador `wgpu` reutilizável entre frames e em renderização offscreen.
pub struct TileRenderer {
    bg_pipeline: wgpu::RenderPipeline,
    tile_pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    tile_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    texture_format: wgpu::TextureFormat,
    target_format: wgpu::TextureFormat,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    gpu_tiles: HashMap<GpuTileKey, CachedGpuTile>,
    gpu_capacity: usize,
    tick: u64,
    planned_draws: Vec<PlannedDraw>,
    instances_scratch: Vec<QuadInstance>,
}

impl TileRenderer {
    /// Cria pipelines e recursos permanentes para o formato de superfície `target_format`.
    #[must_use]
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rm_tile_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("tile.wgsl").into()),
        });

        let (camera_buffer, camera_bgl, camera_bind_group) = create_camera_resources(device);
        let tile_bind_group_layout = create_tile_bind_group_layout(device);
        let bg_pipeline = create_bg_pipeline(device, &shader, &camera_bgl, target_format);
        let tile_pipeline = create_tile_pipeline(
            device,
            &shader,
            &camera_bgl,
            &tile_bind_group_layout,
            target_format,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rm_tile_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let texture_format = if target_format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let initial_capacity = 128;
        let instance_buffer = create_instance_buffer(device, initial_capacity);

        Self {
            bg_pipeline,
            tile_pipeline,
            camera_buffer,
            camera_bind_group,
            tile_bind_group_layout,
            sampler,
            texture_format,
            target_format,
            instance_buffer,
            instance_capacity: initial_capacity,
            gpu_tiles: HashMap::new(),
            gpu_capacity: DEFAULT_GPU_CACHE_CAPACITY,
            tick: 0,
            planned_draws: Vec::new(),
            instances_scratch: Vec::with_capacity(128),
        }
    }

    /// Quantidade de tiles atualmente em cache na GPU.
    #[must_use]
    pub fn cached_tile_count(&self) -> usize {
        self.gpu_tiles.len()
    }

    /// Estimativa de bytes ocupados pelas texturas de tiles na GPU.
    #[must_use]
    pub fn estimated_gpu_bytes(&self) -> u64 {
        self.gpu_tiles.values().map(|t| t.byte_size).sum()
    }

    /// Formato da superfície/alvo de renderização configurado nos pipelines.
    #[must_use]
    pub const fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Verifica se um tile específico já está carregado na GPU.
    #[must_use]
    pub fn has_tile(&self, source_id: &str, coord: TileCoord) -> bool {
        self.gpu_tiles.contains_key(&GpuTileKey {
            source_id: source_id.to_owned(),
            coord,
        })
    }

    /// Envia novos tiles decodificados para a GPU e despeja os menos usados se exceder o limite.
    pub fn upload_tiles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uploads: &[DecodedTileUpload],
    ) {
        let _span = tracing::debug_span!("tile_upload", count = uploads.len()).entered();
        for upload in uploads {
            if upload.width == 0 || upload.height == 0 {
                continue;
            }
            let expected_len = (upload.width as usize) * (upload.height as usize) * 4;
            if upload.rgba.len() != expected_len {
                continue;
            }

            let key = GpuTileKey {
                source_id: upload.source_id.clone(),
                coord: upload.coord,
            };
            self.tick = self.tick.wrapping_add(1);

            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("rm_tile_tex"),
                size: wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.texture_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });

            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.width * 4),
                    rows_per_image: Some(upload.height),
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rm_tile_bg"),
                layout: &self.tile_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });

            self.gpu_tiles.insert(
                key,
                CachedGpuTile {
                    _texture: texture,
                    bind_group,
                    last_used_tick: self.tick,
                    byte_size: expected_len as u64,
                },
            );
        }

        self.evict_if_needed();
    }

    fn evict_if_needed(&mut self) {
        if self.gpu_tiles.len() <= self.gpu_capacity {
            return;
        }
        let target_len = self.gpu_capacity * 9 / 10;
        let to_remove = self.gpu_tiles.len().saturating_sub(target_len);
        let mut entries: Vec<(u64, GpuTileKey)> = self
            .gpu_tiles
            .iter()
            .map(|(k, v)| (v.last_used_tick, k.clone()))
            .collect();
        entries.sort_by_key(|(tick, _)| *tick);
        for (_, key) in entries.into_iter().take(to_remove) {
            self.gpu_tiles.remove(&key);
        }
    }

    /// Prepara os uniforms e instâncias para o frame atual.
    #[allow(clippy::cast_possible_truncation)]
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &FrameScene) {
        let _span = tracing::debug_span!("tile_prepare").entered();
        self.tick = self.tick.wrapping_add(1);
        let [vp_w, vp_h] = scene.camera.viewport_size_px();
        let (sin_b, cos_b) = scene.camera.bearing_rad().sin_cos();

        let uniform = CameraUniform {
            half_viewport_px: [(vp_w * 0.5).max(0.5), (vp_h * 0.5).max(0.5)],
            cos_sin_bearing: [cos_b as f32, sin_b as f32],
            background_rgba: scene.background_rgba,
        };
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));

        self.planned_draws.clear();
        self.instances_scratch.clear();
        let (center_u, center_v) = mercator::lonlat_to_unit(scene.camera.center);
        let world = mercator::world_size_px(scene.camera.zoom, TILE_SIZE_PX);

        for layer in &scene.layers {
            if layer.opacity <= 0.0 {
                continue;
            }
            let (_, visible) = scene.camera.visible_tiles(layer.min_zoom, layer.max_zoom);
            for pos_tile in visible {
                if let Some((used_coord, uv_rect)) =
                    self.resolve_tile_or_ancestor(&layer.source_id, pos_tile.coord)
                {
                    let (left_u, top_v, right_u, bottom_v) = pos_tile.coord.unit_bounds();
                    let wrap = f64::from(pos_tile.wrap_x);
                    let rel_min_px = [
                        ((left_u + wrap - center_u) * world) as f32,
                        ((top_v - center_v) * world) as f32,
                    ];
                    let rel_max_px = [
                        ((right_u + wrap - center_u) * world) as f32,
                        ((bottom_v - center_v) * world) as f32,
                    ];
                    self.instances_scratch.push(QuadInstance {
                        rel_min_px,
                        rel_max_px,
                        uv_rect,
                        opacity: layer.opacity.clamp(0.0, 1.0),
                    });
                    self.planned_draws.push(PlannedDraw {
                        key: GpuTileKey {
                            source_id: layer.source_id.clone(),
                            coord: used_coord,
                        },
                    });
                }
            }
        }

        if self.instances_scratch.len() > self.instance_capacity {
            self.instance_capacity = self.instances_scratch.len().next_power_of_two();
            self.instance_buffer = create_instance_buffer(device, self.instance_capacity);
        }

        if !self.instances_scratch.is_empty() {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.instances_scratch),
            );
        }
    }

    fn resolve_tile_or_ancestor(
        &mut self,
        source_id: &str,
        leaf: TileCoord,
    ) -> Option<(TileCoord, [f32; 4])> {
        let mut current = Some(leaf);
        while let Some(candidate) = current {
            let key = GpuTileKey {
                source_id: source_id.to_owned(),
                coord: candidate,
            };
            if let Some(entry) = self.gpu_tiles.get_mut(&key) {
                entry.last_used_tick = self.tick;
                if let Some(uv) = leaf.uv_subrect_in_ancestor(candidate) {
                    return Some((candidate, uv));
                }
            }
            current = candidate.parent();
        }
        None
    }

    /// Emite os comandos de desenho dentro de um `RenderPass` ativo.
    #[allow(clippy::cast_possible_truncation)]
    pub fn paint(&self, render_pass: &mut wgpu::RenderPass<'_>) {
        render_pass.set_pipeline(&self.bg_pipeline);
        render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
        render_pass.draw(0..6, 0..1);

        if self.planned_draws.is_empty() {
            return;
        }

        render_pass.set_pipeline(&self.tile_pipeline);
        render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
        render_pass.set_vertex_buffer(0, self.instance_buffer.slice(..));

        for (idx, draw) in self.planned_draws.iter().enumerate() {
            if let Some(tile) = self.gpu_tiles.get(&draw.key) {
                let inst = idx as u32;
                render_pass.set_bind_group(1, &tile.bind_group, &[]);
                render_pass.draw(0..6, inst..(inst + 1));
            }
        }
    }

    /// Renderiza `scene` em uma textura offscreen de dimensões `(width, height)` e retorna os bytes RGBA.
    pub fn render_offscreen(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        scene: &FrameScene,
    ) -> Vec<u8> {
        let width = width.max(1);
        let height = height.max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rm_offscreen_target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.texture_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        self.prepare(device, queue, scene);

        let bytes_per_pixel = 4u32;
        let unpadded_row = width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = unpadded_row.div_ceil(align) * align;
        let buffer_size = u64::from(padded_row) * u64::from(height);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rm_offscreen_readback"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rm_offscreen_encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rm_offscreen_pass"),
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

fn create_camera_resources(
    device: &wgpu::Device,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("rm_camera_uniform"),
        contents: bytemuck::bytes_of(&CameraUniform {
            half_viewport_px: [640.0, 400.0],
            cos_sin_bearing: [1.0, 0.0],
            background_rgba: [0.05, 0.07, 0.12, 1.0],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("rm_camera_bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rm_camera_bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    });
    (buffer, bgl, bind_group)
}

fn create_tile_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("rm_tile_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_bg_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    camera_bgl: &wgpu::BindGroupLayout,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("rm_bg_pipeline_layout"),
        bind_group_layouts: &[Some(camera_bgl)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rm_bg_pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_bg"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_bg"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_tile_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    camera_bgl: &wgpu::BindGroupLayout,
    tile_bgl: &wgpu::BindGroupLayout,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("rm_tile_pipeline_layout"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl)],
        immediate_size: 0,
    });
    let instance_attrs = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("rm_tile_pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_tile"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<QuadInstance>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attrs,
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
            entry_point: Some("fs_tile"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rm_tile_instances"),
        size: (capacity.max(1) * size_of::<QuadInstance>()) as wgpu::BufferAddress,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_crs::LonLat;

    #[test]
    fn renderiza_tile_offscreen_em_wgpu() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            // Ambiente headless sem driver gráfico disponível; não falha o CI.
            return;
        };

        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        else {
            return;
        };

        let mut renderer = TileRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);

        // Tile 0/0/0 (2x2): quadrante superior esquerdo vermelho, inferior direito azul.
        let upload = DecodedTileUpload {
            source_id: "teste".to_owned(),
            coord: TileCoord::new(0, 0, 0),
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, // linha superior: vermelho, verde
                255, 255, 0, 255, 0, 0, 255, 255, // linha inferior: amarelo, azul
            ],
        };
        renderer.upload_tiles(&device, &queue, &[upload]);
        assert!(renderer.has_tile("teste", TileCoord::new(0, 0, 0)));

        let mut cam = Camera2D::default();
        cam.center = LonLat::new(0.0, 0.0);
        cam.zoom = 0.0;
        cam.bearing_rad = 0.0;
        cam.set_viewport_size(256.0, 256.0);

        let scene = FrameScene {
            camera: cam,
            background_rgba: [0.0, 0.0, 0.0, 1.0],
            layers: vec![LayerDrawSpec {
                source_id: "teste".to_owned(),
                min_zoom: 0,
                max_zoom: 0,
                opacity: 1.0,
            }],
        };

        let pixels = renderer.render_offscreen(&device, &queue, 256, 256, &scene);
        assert_eq!(pixels.len(), 256 * 256 * 4);

        // Canto superior esquerdo deve ser vermelho (R > 220, B < 30).
        let tl_idx = (16 * 256 + 16) * 4;
        assert!(pixels[tl_idx] > 220, "R={}", pixels[tl_idx]);
        assert!(pixels[tl_idx + 2] < 30, "B={}", pixels[tl_idx + 2]);

        // Canto inferior direito deve ser azul (B > 220, R < 30).
        let br_idx = (240 * 256 + 240) * 4;
        assert!(pixels[br_idx + 2] > 220, "B={}", pixels[br_idx + 2]);
        assert!(pixels[br_idx] < 30, "R={}", pixels[br_idx]);
    }

    #[test]
    fn overzoom_usa_tile_ancestral_como_zoom_digital() {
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

        let mut renderer = TileRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);

        // Tile raiz z=0 (2x2): verde em todo lugar.
        let raiz = DecodedTileUpload {
            source_id: "teste".to_owned(),
            coord: TileCoord::new(0, 0, 0),
            width: 2,
            height: 2,
            rgba: vec![
                0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255,
            ],
        };
        renderer.upload_tiles(&device, &queue, &[raiz]);
        assert!(renderer.has_tile("teste", TileCoord::new(0, 0, 0)));

        // Tenta renderizar um tile em z=19 (overzoom) sobre a raiz.
        // Como z=19 não está disponível, o render deve usar o ancestral z=0
        // com zoom digital (ampliação bilinear da raiz).
        let mut cam = Camera2D::default();
        cam.center = LonLat::new(0.0, 0.0);
        cam.zoom = 19.0;
        cam.bearing_rad = 0.0;
        cam.set_viewport_size(256.0, 256.0);

        let scene = FrameScene {
            camera: cam,
            background_rgba: [0.0, 0.0, 0.0, 1.0],
            layers: vec![LayerDrawSpec {
                source_id: "teste".to_owned(),
                min_zoom: 0,
                max_zoom: 19,
                opacity: 1.0,
            }],
        };

        let pixels = renderer.render_offscreen(&device, &queue, 256, 256, &scene);
        assert_eq!(pixels.len(), 256 * 256 * 4);

        // Como o tile raiz é verde, o overzoom deve mostrar verde (não preto).
        let idx = (100 * 256 + 100) * 4;
        assert!(
            pixels[idx + 1] > 200,
            "G (verde) esperado no overzoom, G={}",
            pixels[idx + 1]
        );
        assert!(
            pixels[idx] < 50,
            "R deve ser baixo (sem vermelho), R={}",
            pixels[idx]
        );
    }
}
