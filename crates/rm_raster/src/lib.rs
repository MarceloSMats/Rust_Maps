//! Leitura `GeoTIFF` sob demanda, pirâmide de tiles em `SQLite` e perfil topográfico do `RustMaps`.

pub mod geotiff;
pub mod profile;
pub mod pyramid;

pub use geotiff::{
    GeoTiffDataset, GeoTiffMeta, GeoTransform, OverviewInfo, RasterError, RasterRenderStyle,
    suggest_zoom_range,
};
pub use profile::{
    ElevationProfile, ElevationSample, ElevationSourceKind, compute_profile_with_sampler,
    export_profile_png, render_profile_chart, sample_geodesic_line,
};
pub use pyramid::{
    RasterLayerConfig, RasterTileEngine, RasterTileEvent, WakeupCallback, compute_raster_source_id,
};

#[cfg(test)]
mod tests {
    use super::*;
    use rm_crs::mercator::lonlat_to_unit;
    use rm_crs::{CrsSpec, LonLat, TileCoord};
    use std::fs::{self, File};
    use std::io::BufWriter;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::{CompressionMethod, PhotometricInterpretation, SampleFormat, Tag};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rm_raster_test_{name}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("criar dir temporário");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_tiled_rgb_geotiff_with_overview(path: &Path) {
        let file = File::create(path).expect("criar geotiff");
        let mut tiff = TiffEncoder::new(BufWriter::new(file)).expect("encoder");

        // IFD 0: 64x64 RGB tiled (tiles 32x32 -> 4 tiles)
        {
            let mut dir = tiff.image_directory().expect("ifd 0");
            write_tiled_rgb_ifd(&mut dir, 64, 64, 32, 32, true);
            dir.finish().expect("finish ifd 0");
        }

        // IFD 1 (overview 2x): 32x32 RGB tiled (tiles 16x16 -> 4 tiles)
        {
            let mut dir = tiff.image_directory().expect("ifd 1");
            write_tiled_rgb_ifd(&mut dir, 32, 32, 16, 16, false);
            dir.finish().expect("finish ifd 1");
        }
    }

    fn write_tiled_rgb_ifd<W: std::io::Write + std::io::Seek>(
        dir: &mut tiff::encoder::DirectoryEncoder<'_, W, tiff::encoder::TiffKindStandard>,
        width: u32,
        height: u32,
        tile_w: u32,
        tile_h: u32,
        with_geotags: bool,
    ) {
        dir.write_tag(Tag::ImageWidth, width).expect("width");
        dir.write_tag(Tag::ImageLength, height).expect("height");
        dir.write_tag(Tag::BitsPerSample, &[8u16, 8, 8][..])
            .expect("bps");
        dir.write_tag(Tag::SamplesPerPixel, 3u16).expect("spp");
        dir.write_tag(Tag::SampleFormat, &[SampleFormat::Uint.to_u16(); 3][..])
            .expect("fmt");
        dir.write_tag(
            Tag::PhotometricInterpretation,
            PhotometricInterpretation::RGB.to_u16(),
        )
        .expect("photo");
        dir.write_tag(Tag::Compression, CompressionMethod::None.to_u16())
            .expect("comp");
        dir.write_tag(Tag::TileWidth, tile_w).expect("tw");
        dir.write_tag(Tag::TileLength, tile_h).expect("th");

        if with_geotags {
            // Cobre [-47.01, -23.01] .. [-46.99, -22.99]
            let scale_x = 0.02 / f64::from(width);
            let scale_y = 0.02 / f64::from(height);
            dir.write_tag(Tag::ModelPixelScaleTag, &[scale_x, scale_y, 0.0][..])
                .expect("scale");
            dir.write_tag(
                Tag::ModelTiepointTag,
                &[0.0, 0.0, 0.0, -47.01, -22.99, 0.0][..],
            )
            .expect("tiepoint");
            let geokeys: [u16; 12] = [1, 1, 0, 2, 1024, 0, 1, 2, 2048, 0, 1, 4326];
            dir.write_tag(Tag::GeoKeyDirectoryTag, &geokeys[..])
                .expect("geokeys");
        }

        let tiles_x = width.div_ceil(tile_w);
        let tiles_y = height.div_ceil(tile_h);
        let mut offsets = Vec::new();
        let mut byte_counts = Vec::new();

        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let mut tile_buf = vec![0u8; (tile_w * tile_h * 3) as usize];
                for ly in 0..tile_h {
                    for lx in 0..tile_w {
                        let gx = tx * tile_w + lx;
                        let gy = ty * tile_h + ly;
                        let idx = ((ly * tile_w + lx) * 3) as usize;
                        tile_buf[idx] = ((gx * 4).min(255)) as u8;
                        tile_buf[idx + 1] = ((gy * 4).min(255)) as u8;
                        tile_buf[idx + 2] = if tx == 0 && ty == 0 { 220 } else { 80 };
                    }
                }
                let off = dir.write_data(&tile_buf[..]).expect("write tile");
                offsets.push(u32::try_from(off).expect("u32 offset"));
                byte_counts.push(u32::try_from(tile_buf.len()).expect("u32 len"));
            }
        }

        dir.write_tag(Tag::TileOffsets, &offsets[..])
            .expect("tile offsets");
        dir.write_tag(Tag::TileByteCounts, &byte_counts[..])
            .expect("tile counts");
    }

    #[allow(clippy::cast_possible_truncation)]
    fn write_float32_dem_geotiff(path: &Path, width: u32, height: u32, nodata_at_origin: bool) {
        let file = File::create(path).expect("criar dem");
        let mut tiff = TiffEncoder::new(BufWriter::new(file)).expect("encoder");
        let mut img = tiff
            .new_image::<colortype::Gray32Float>(width, height)
            .expect("image");

        let scale_x = 0.02 / f64::from(width);
        let scale_y = 0.02 / f64::from(height);
        img.encoder()
            .write_tag(Tag::ModelPixelScaleTag, &[scale_x, scale_y, 0.0][..])
            .expect("scale");
        img.encoder()
            .write_tag(
                Tag::ModelTiepointTag,
                &[0.0, 0.0, 0.0, -47.01, -22.99, 0.0][..],
            )
            .expect("tiepoint");
        let geokeys: [u16; 12] = [1, 1, 0, 2, 1024, 0, 1, 2, 2048, 0, 1, 4326];
        img.encoder()
            .write_tag(Tag::GeoKeyDirectoryTag, &geokeys[..])
            .expect("geokeys");
        img.encoder()
            .write_tag(Tag::GdalNodata, "-9999")
            .expect("nodata");

        let mut data = Vec::with_capacity((width * height) as usize);
        for row in 0..height {
            for col in 0..width {
                if nodata_at_origin && row == 0 && col == 0 {
                    data.push(-9999.0_f32);
                } else {
                    // Sobe até o meio em X, depois desce suavemente
                    let half = f64::from(width) / 2.0;
                    let c = f64::from(col);
                    let ridge = 200.0 - (c - half).abs() * 4.0 + f64::from(row) * 2.0;
                    data.push(ridge as f32);
                }
            }
        }
        img.write_data(&data).expect("write dem");
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn tile_for_lonlat(ll: LonLat, zoom: u8) -> TileCoord {
        let (u, v) = lonlat_to_unit(ll);
        let grid = f64::from(TileCoord::grid_size(zoom));
        TileCoord::new(
            zoom,
            (u * grid).floor().clamp(0.0, grid - 1.0) as u32,
            (v * grid).floor().clamp(0.0, grid - 1.0) as u32,
        )
    }

    #[test]
    fn geotiff_rgb_tiled_com_overview_le_blocos_sob_demanda() {
        let dir = TempDirGuard::new("rgb_tiled");
        let tif_path = dir.path.join("orto_tiled.tif");
        write_tiled_rgb_geotiff_with_overview(&tif_path);

        let mut ds = GeoTiffDataset::open(&tif_path).expect("abrir geotiff");
        assert_eq!(ds.meta().width, 64);
        assert_eq!(ds.meta().height, 64);
        assert_eq!(ds.meta().band_count, 3);
        assert_eq!(ds.meta().crs, CrsSpec::Epsg(4326));
        assert_eq!(ds.meta().overviews.len(), 2);
        assert!(ds.meta().overviews[0].is_tiled);
        assert_eq!(ds.meta().overviews[0].chunk_width, 32);
        assert_eq!(ds.chunks_decoded_count(), 0);
        assert_eq!(ds.choose_overview(1.0, 1.0), 0);
        assert_eq!(ds.choose_overview(2.2, 2.2), 1);

        // Renderiza tile que intersecta o centro do raster
        let coord = tile_for_lonlat(LonLat::new(-47.0, -23.0), 14);
        let rgba = ds
            .render_mercator_tile(coord, RasterRenderStyle::Rgb)
            .expect("tile deve cobrir o raster");
        assert_eq!(rgba.len(), 256 * 256 * 4);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] == 255));
        assert!(ds.chunks_decoded_count() > 0);
        assert!(ds.cached_chunk_count() <= 64);

        // Tile distante deve ser rejeitado sem decodificar blocos extras
        let prev_decoded = ds.chunks_decoded_count();
        let far_coord = tile_for_lonlat(LonLat::new(10.0, 10.0), 14);
        assert!(
            ds.render_mercator_tile(far_coord, RasterRenderStyle::Rgb)
                .is_none()
        );
        assert_eq!(ds.chunks_decoded_count(), prev_decoded);
    }

    #[test]
    fn geotiff_dem_float32_com_geokeys_nodata_e_interpolacao_bilinear() {
        let dir = TempDirGuard::new("dem_f32");
        let dem_path = dir.path.join("dem.tif");
        write_float32_dem_geotiff(&dem_path, 32, 32, true);

        let mut ds = GeoTiffDataset::open(&dem_path).expect("abrir dem");
        assert_eq!(ds.meta().crs, CrsSpec::Epsg(4326));
        assert_eq!(ds.meta().nodata, Some(-9999.0));
        assert!(ds.meta().is_likely_dem);

        let scale_x = 0.02 / 32.0;
        let scale_y = 0.02 / 32.0;

        // Centro do pixel (0, 0) é nodata (-9999)
        let nodata_pt = LonLat::new(-47.01 + 0.5 * scale_x, -22.99 - 0.5 * scale_y);
        assert_eq!(ds.sample_elevation_wgs84(nodata_pt), None);

        // Fora dos limites
        assert_eq!(ds.sample_elevation_wgs84(LonLat::new(-48.0, -23.0)), None);

        // Ponto entre centros de pixels válidos (col=4.5 -> x=4..5, row=4.5 -> y=4..5)
        let valid_pt = LonLat::new(-47.01 + 5.0 * scale_x, -22.99 - 5.0 * scale_y);
        let elev = ds.sample_elevation_wgs84(valid_pt).expect("amostra válida");
        assert!(elev > 140.0 && elev < 200.0, "elev={elev}");

        // Renderização hipsométrica do tile
        let coord = tile_for_lonlat(LonLat::new(-47.0, -23.0), 14);
        let rgba = ds
            .render_mercator_tile(coord, RasterRenderStyle::DemHypsometric)
            .expect("tile dem");
        assert_eq!(rgba.len(), 256 * 256 * 4);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] == 255));
    }

    #[test]
    fn raster_tile_engine_grava_e_rele_piramide_no_sqlite() {
        let dir = TempDirGuard::new("pyramid_sqlite");
        let tif_path = dir.path.join("orto.tif");
        let db_path = dir.path.join("pyramid.sqlite");
        write_tiled_rgb_geotiff_with_overview(&tif_path);

        let ds = GeoTiffDataset::open(&tif_path).expect("abrir");
        let layer = RasterLayerConfig::from_meta(
            "layer-1".to_owned(),
            "Orto Teste".to_owned(),
            ds.meta(),
            RasterRenderStyle::Rgb,
        )
        .expect("config");
        let coord = tile_for_lonlat(LonLat::new(-47.0, -23.0), 14);
        let source_id = layer.source_id.clone();

        // 1ª sessão: cache miss -> renderiza com rayon e grava no SQLite
        {
            let wakeups = Arc::new(AtomicUsize::new(0));
            let wake_clone = Arc::clone(&wakeups);
            let engine = RasterTileEngine::spawn(
                Some(&db_path),
                64 * 1024 * 1024,
                Some(Arc::new(move || {
                    wake_clone.fetch_add(1, Ordering::Relaxed);
                })),
            )
            .expect("spawn engine 1");

            engine.register_layer(layer.clone());
            engine.request_tiles(vec![(source_id.clone(), coord)]);

            let ev = engine.recv_event().expect("evento tile");
            match ev {
                RasterTileEvent::TileReady {
                    source_id: got_src,
                    coord: got_c,
                    width,
                    height,
                    rgba,
                } => {
                    assert_eq!(got_src, source_id);
                    assert_eq!(got_c, coord);
                    assert_eq!((width, height), (256, 256));
                    assert_eq!(rgba.len(), 256 * 256 * 4);
                }
                RasterTileEvent::TileUnavailable { .. } => panic!("tile deveria estar disponível"),
            }
            assert_eq!(engine.render_count(), 1);
            assert!(wakeups.load(Ordering::Relaxed) >= 1);
            let stats = engine.cache_stats().expect("stats");
            assert_eq!(stats.tile_count, 1);
        }

        // 2ª sessão no mesmo SQLite: cache hit -> render_count permanece 0
        {
            let engine2 = RasterTileEngine::spawn(Some(&db_path), 64 * 1024 * 1024, None)
                .expect("spawn engine 2");
            engine2.register_layer(layer);
            engine2.request_tiles(vec![(source_id.clone(), coord)]);

            std::thread::sleep(Duration::from_millis(20));
            let ev = engine2.recv_event().expect("evento cache hit");
            match ev {
                RasterTileEvent::TileReady {
                    width,
                    height,
                    rgba,
                    ..
                } => {
                    assert_eq!((width, height), (256, 256));
                    assert_eq!(rgba.len(), 256 * 256 * 4);
                }
                RasterTileEvent::TileUnavailable { .. } => {
                    panic!("tile cacheado deveria estar disponível")
                }
            }
            assert_eq!(engine2.render_count(), 0);
        }
    }

    #[test]
    fn perfil_topografico_prioriza_dem_local_estatisticas_e_exporta_png() {
        let dir = TempDirGuard::new("profile");
        let dem_path = dir.path.join("fazenda_dem.tif");
        let png_path = dir.path.join("perfil.png");
        write_float32_dem_geotiff(&dem_path, 40, 40, false);

        // Linha começa dentro do DEM (-47.008, -23.000) e sai para fora (-46.985, -23.000)
        let coords = [LonLat::new(-47.008, -23.000), LonLat::new(-46.985, -23.000)];
        let mut fallback_calls = Vec::new();

        let profile = compute_profile_with_sampler(&coords, 25, &[dem_path], |ll| {
            fallback_calls.push(ll);
            (Some(120.0), ElevationSourceKind::TerrariumCache)
        })
        .expect("computar perfil");

        assert_eq!(profile.samples.len(), 25);
        assert!(profile.total_distance_m > 2000.0);
        assert!(profile.total_ascent_m > 10.0);
        assert!(profile.total_descent_m > 10.0);
        assert!(profile.max_slope_pct > 0.0);
        assert!(profile.avg_slope_pct > 0.0);

        // Pontos dentro de [-47.01, -46.99] nunca devem acionar o fallback
        assert!(
            fallback_calls
                .iter()
                .all(|ll| ll.lon > -46.9901 || ll.lon < -47.0101),
            "fallback chamado dentro do DEM local: {fallback_calls:?}"
        );
        assert!(
            profile
                .samples
                .iter()
                .any(|s| matches!(s.source, ElevationSourceKind::LocalDem(_)))
        );
        assert!(
            profile
                .samples
                .iter()
                .any(|s| s.source == ElevationSourceKind::TerrariumCache)
        );
        assert!(profile.source_summary.contains("DEM local"));
        assert!(profile.source_summary.contains("Terrarium (cache)"));

        export_profile_png(&png_path, &profile, "Perfil Fazenda São José", 800, 360)
            .expect("exportar png");
        let decoded = image::open(&png_path).expect("ler png gerado");
        assert_eq!(decoded.width(), 800);
        assert_eq!(decoded.height(), 360);
    }

    #[test]
    fn geotiff_fallback_worldfile_e_prj() {
        let dir = TempDirGuard::new("worldfile_prj");
        let tif_path = dir.path.join("mapa.tif");
        let tfw_path = dir.path.join("mapa.tfw");
        let prj_path = dir.path.join("mapa.prj");

        {
            let file = File::create(&tif_path).expect("criar tif");
            let mut tiff = TiffEncoder::new(BufWriter::new(file)).expect("encoder");
            let pixels = vec![180u8; 8 * 8 * 3];
            tiff.write_image::<colortype::RGB8>(8, 8, &pixels)
                .expect("write rgb");
        }

        fs::write(&tfw_path, "0.001\n0.0\n0.0\n-0.001\n-47.0005\n-22.9995\n").expect("tfw");
        fs::write(
            &prj_path,
            r#"GEOGCS["SIRGAS 2000",DATUM["Sistema_de_Referencia_Geocentrico_para_las_AmericaS_2000",SPHEROID["GRS 1980",6378137,298.257222101]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#,
        )
        .expect("prj");

        let ds = GeoTiffDataset::open(&tif_path).expect("abrir com worldfile");
        assert_eq!(ds.meta().crs, CrsSpec::Epsg(4674));
        assert!((ds.meta().geo_transform.origin_x - (-47.001)).abs() < 1e-9);
        assert!((ds.meta().geo_transform.origin_y - (-22.999)).abs() < 1e-9);
    }
}
