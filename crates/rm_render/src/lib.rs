//! Motor de renderização `wgpu` e câmera do `RustMaps`.

pub mod camera;
pub mod tile_renderer;
pub mod vector_renderer;

pub use camera::{Camera, Camera2D, DEFAULT_CENTER, DEFAULT_ZOOM, MAX_ZOOM, MIN_ZOOM};
pub use tile_renderer::{DecodedTileUpload, FrameScene, LayerDrawSpec, TileRenderer};
pub use vector_renderer::{TessellationStats, VectorRenderer, VectorScene, tessellate_layer_cpu};

use rm_core::{LayerId, VectorLayer};
use std::collections::HashMap;
use std::sync::Arc;

/// Prepara tiles raster e feições vetoriais e compõe ambos em uma textura offscreen única,
/// retornando os pixels em formato RGBA (`width * height * 4` bytes).
#[allow(clippy::too_many_arguments, clippy::implicit_hasher)]
pub fn render_composite_offscreen(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tile_renderer: &mut TileRenderer,
    vector_renderer: &mut VectorRenderer,
    width: u32,
    height: u32,
    tile_scene: &FrameScene,
    vector_layers: &HashMap<LayerId, Arc<VectorLayer>>,
    vector_scene: &VectorScene,
) -> Vec<u8> {
    let width = width.max(1);
    let height = height.max(1);
    let format = tile_renderer.target_format();

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rm_composite_offscreen_tex"),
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

    tile_renderer.prepare(device, queue, tile_scene);
    vector_renderer.prepare(device, queue, vector_layers, vector_scene);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("rm_composite_encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rm_composite_pass"),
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
        tile_renderer.paint(&mut pass);
        vector_renderer.paint(&mut pass);
    }

    readback_texture_rgba(device, queue, encoder, &texture, width, height, format)
}

fn readback_texture_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Vec<u8> {
    let unpadded_row = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_row = unpadded_row.div_ceil(align) * align;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rm_composite_readback"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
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

    if matches!(
        format,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    ) {
        for px in pixels.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }

    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    use rm_core::WorkspaceState;
    use rm_crs::{LonLat, TileCoord};

    #[test]
    fn composicao_offscreen_combina_tiles_e_vetores() {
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
        let mut tile_renderer = TileRenderer::new(&device, format);
        let mut vector_renderer = VectorRenderer::new(&device, format);

        // Tile 0/0/0 verde sólido para contrastar com a geometria vetorial em Brasília.
        tile_renderer.upload_tiles(
            &device,
            &queue,
            &[DecodedTileUpload {
                source_id: "fundo".to_owned(),
                coord: TileCoord::new(0, 0, 0),
                width: 1,
                height: 1,
                rgba: vec![20, 160, 40, 255],
            }],
        );

        let layer = WorkspaceState::create_sample_layer("Brasília", 3);
        let layer_id = layer.id;
        let mut layers = HashMap::new();
        layers.insert(layer_id, Arc::new(layer));

        let mut cam = Camera2D::default();
        cam.center = LonLat::new(-47.895, -15.798);
        cam.zoom = 12.5;
        cam.set_viewport_size(256.0, 256.0);

        let tile_scene = FrameScene {
            camera: cam.clone(),
            background_rgba: [0.0, 0.0, 0.0, 1.0],
            layers: vec![LayerDrawSpec {
                source_id: "fundo".to_owned(),
                min_zoom: 0,
                max_zoom: 0,
                opacity: 1.0,
            }],
        };
        let vector_scene = VectorScene {
            camera: cam,
            visible_layers: vec![(layer_id, 1.0)],
            selected: vec![],
        };

        let pixels = render_composite_offscreen(
            &device,
            &queue,
            &mut tile_renderer,
            &mut vector_renderer,
            256,
            256,
            &tile_scene,
            &layers,
            &vector_scene,
        );
        assert_eq!(pixels.len(), 256 * 256 * 4);

        let green_bg_pixels = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[1] > 140 && px[0] < 40 && px[2] < 60)
            .count();
        let non_green_vector_pixels = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 100 || px[2] > 80)
            .count();

        assert!(
            green_bg_pixels > 10_000,
            "fundo raster deveria aparecer: {green_bg_pixels}"
        );
        assert!(
            non_green_vector_pixels > 100,
            "vetores sobrepostos deveriam aparecer: {non_green_vector_pixels}"
        );
    }
}
