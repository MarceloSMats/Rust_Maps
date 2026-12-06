//! Câmera 2D (`WebMercator`) com zoom suave ancorado no cursor e inércia de arraste.

use rm_crs::{LonLat, PositionedTile, mercator, tile};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const MIN_ZOOM: f64 = 1.5;
pub const MAX_ZOOM: f64 = 23.0;
pub const TILE_SIZE_PX: f64 = 256.0;
pub const DEFAULT_CENTER: LonLat = LonLat::new(-51.9253, -14.2350);
pub const DEFAULT_ZOOM: f64 = 4.2;
const MAX_VISIBLE_TILES: usize = 256;

/// Interface comum de câmera (prepara o terreno para o globo 3D futuro).
pub trait Camera {
    fn center_lonlat(&self) -> LonLat;
    fn zoom(&self) -> f64;
    fn bearing_rad(&self) -> f64;
    fn pitch_rad(&self) -> f64 {
        0.0
    }
    fn viewport_size_px(&self) -> [f32; 2];
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ZoomAnimation {
    target_zoom: f64,
    anchor_offset_px: [f64; 2],
    anchor_unit: (f64, f64),
}

/// Câmera 2D sobre `WebMercator` com precisão `f64` na CPU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera2D {
    pub center: LonLat,
    pub zoom: f64,
    /// Rotação no sentido horário em radianos (`0.0` = norte para cima).
    pub bearing_rad: f64,
    #[serde(skip)]
    viewport_px: [f32; 2],
    #[serde(skip)]
    zoom_anim: Option<ZoomAnimation>,
    #[serde(skip)]
    drag_velocity_px: [f64; 2],
    #[serde(skip)]
    is_dragging: bool,
    #[serde(skip)]
    coasting: bool,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            center: DEFAULT_CENTER,
            zoom: DEFAULT_ZOOM,
            bearing_rad: 0.0,
            viewport_px: [1280.0, 800.0],
            zoom_anim: None,
            drag_velocity_px: [0.0, 0.0],
            is_dragging: false,
            coasting: false,
        }
    }
}

impl Camera for Camera2D {
    fn center_lonlat(&self) -> LonLat {
        self.center
    }

    fn zoom(&self) -> f64 {
        self.zoom
    }

    fn bearing_rad(&self) -> f64 {
        self.bearing_rad
    }

    fn viewport_size_px(&self) -> [f32; 2] {
        self.viewport_px
    }
}

impl Camera2D {
    /// Atualiza o tamanho lógico do viewport (em pixels lógicos / pontos).
    pub fn set_viewport_size(&mut self, width: f32, height: f32) {
        self.viewport_px = [width.max(1.0), height.max(1.0)];
    }

    /// Tamanho do mundo em pixels lógicos no zoom atual.
    #[must_use]
    pub fn world_px(&self) -> f64 {
        mercator::world_size_px(self.zoom, TILE_SIZE_PX)
    }

    /// Converte coordenada geográfica (WGS84) para pixels relativos ao canto superior esquerdo do viewport.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn lonlat_to_local_px(&self, ll: LonLat) -> [f32; 2] {
        let (unit_u, unit_v) = mercator::lonlat_to_unit(ll);
        let (center_u, center_v) = mercator::lonlat_to_unit(self.center);
        let world = self.world_px();
        let dx = (unit_u - center_u) * world;
        let dy = (unit_v - center_v) * world;

        let (sin_b, cos_b) = self.bearing_rad.sin_cos();
        let sx = dx * cos_b - dy * sin_b;
        let sy = dx * sin_b + dy * cos_b;

        [
            0.5 * self.viewport_px[0] + (sx as f32),
            0.5 * self.viewport_px[1] + (sy as f32),
        ]
    }

    /// Converte posição em pixels relativos ao canto superior esquerdo do viewport para WGS84.
    #[must_use]
    pub fn local_px_to_lonlat(&self, pos_px: [f32; 2]) -> LonLat {
        let (unit_u, unit_v) = self.local_px_to_unit(pos_px);
        let mut ll = mercator::unit_to_lonlat(unit_u, unit_v.clamp(0.0, 1.0));
        ll.lon = mercator::wrap_lon(ll.lon);
        ll
    }

    /// Converte posição local no viewport para unidades `WebMercator` (sem clamp horizontal).
    #[must_use]
    pub fn local_px_to_unit(&self, pos_px: [f32; 2]) -> (f64, f64) {
        let sx = f64::from(pos_px[0] - 0.5 * self.viewport_px[0]);
        let sy = f64::from(pos_px[1] - 0.5 * self.viewport_px[1]);

        let (sin_b, cos_b) = self.bearing_rad.sin_cos();
        let dx = sx * cos_b + sy * sin_b;
        let dy = -sx * sin_b + sy * cos_b;

        let (center_u, center_v) = mercator::lonlat_to_unit(self.center);
        let world = self.world_px();
        (center_u + dx / world, center_v + dy / world)
    }

    /// Desloca a câmera pelo delta em pixels do ponteiro (pan imediato).
    pub fn pan_by_px(&mut self, delta: [f32; 2]) {
        let sx = -f64::from(delta[0]);
        let sy = -f64::from(delta[1]);

        let (sin_b, cos_b) = self.bearing_rad.sin_cos();
        let dx = sx * cos_b + sy * sin_b;
        let dy = -sx * sin_b + sy * cos_b;

        let (center_u, center_v) = mercator::lonlat_to_unit(self.center);
        let world = self.world_px();
        let next_u = center_u + dx / world;
        let next_v = (center_v + dy / world).clamp(0.0, 1.0);

        let mut next = mercator::unit_to_lonlat(next_u, next_v);
        next.lon = mercator::wrap_lon(next.lon);
        next.lat = next.lat.clamp(-mercator::MAX_LAT, mercator::MAX_LAT);
        self.center = next;
    }

    /// Inicia um arraste de pan, interrompendo eventual inércia anterior.
    pub fn begin_drag(&mut self) {
        self.is_dragging = true;
        self.coasting = false;
        self.drag_velocity_px = [0.0, 0.0];
        self.zoom_anim = None;
    }

    /// Atualiza o pan durante o arraste e registra a velocidade para inércia.
    pub fn drag_by(&mut self, delta: [f32; 2], dt_secs: f64) {
        self.pan_by_px(delta);
        let dt = dt_secs.clamp(0.002, 0.05);
        let vx = f64::from(delta[0]) / dt;
        let vy = f64::from(delta[1]) / dt;
        self.drag_velocity_px = [
            0.45 * self.drag_velocity_px[0] + 0.55 * vx,
            0.45 * self.drag_velocity_px[1] + 0.55 * vy,
        ];
    }

    /// Finaliza o arraste e ativa a desaceleração por inércia se houve movimento rápido.
    pub fn end_drag(&mut self) {
        self.is_dragging = false;
        let speed = self.drag_velocity_px[0].hypot(self.drag_velocity_px[1]);
        self.coasting = speed > 60.0;
        if !self.coasting {
            self.drag_velocity_px = [0.0, 0.0];
        }
    }

    /// Rotaciona o mapa pelo arraste horizontal em pixels.
    pub fn rotate_by_px(&mut self, delta_x: f32) {
        if delta_x != 0.0 {
            self.bearing_rad = (self.bearing_rad + f64::from(delta_x) * 0.005).rem_euclid(TAU);
        }
    }

    /// Aplica zoom imediato mantendo o ponto `anchor_px` sobre a mesma coordenada.
    pub fn zoom_around_immediate(&mut self, anchor_px: [f32; 2], zoom_delta: f64) {
        let anchor_unit = self.local_px_to_unit(anchor_px);
        let offset = [
            f64::from(anchor_px[0] - 0.5 * self.viewport_px[0]),
            f64::from(anchor_px[1] - 0.5 * self.viewport_px[1]),
        ];
        self.zoom = (self.zoom + zoom_delta).clamp(MIN_ZOOM, MAX_ZOOM);
        self.align_center_to_anchor(offset, anchor_unit);
        self.zoom_anim = None;
    }

    /// Agenda zoom suave mantendo o ponto `anchor_px` fixo sob o cursor.
    pub fn zoom_around_animated(&mut self, anchor_px: [f32; 2], zoom_delta: f64) {
        let base_target = self.zoom_anim.map_or(self.zoom, |a| a.target_zoom);
        let target_zoom = (base_target + zoom_delta).clamp(MIN_ZOOM, MAX_ZOOM);
        let offset = [
            f64::from(anchor_px[0] - 0.5 * self.viewport_px[0]),
            f64::from(anchor_px[1] - 0.5 * self.viewport_px[1]),
        ];
        let anchor_unit = self.local_px_to_unit(anchor_px);
        self.zoom_anim = Some(ZoomAnimation {
            target_zoom,
            anchor_offset_px: offset,
            anchor_unit,
        });
        self.coasting = false;
    }

    /// Agenda zoom suave em torno do centro do viewport.
    pub fn zoom_by_animated(&mut self, zoom_delta: f64) {
        let center_px = [0.5 * self.viewport_px[0], 0.5 * self.viewport_px[1]];
        self.zoom_around_animated(center_px, zoom_delta);
    }

    /// Avança animações de zoom suave e inércia; retorna `true` se ainda está animando.
    #[allow(clippy::cast_possible_truncation)]
    pub fn step(&mut self, dt_secs: f64) -> bool {
        let dt = dt_secs.clamp(0.001, 0.05);
        let mut active = false;

        if let Some(anim) = self.zoom_anim {
            let diff = anim.target_zoom - self.zoom;
            if diff.abs() < 0.002 {
                self.zoom = anim.target_zoom;
                self.align_center_to_anchor(anim.anchor_offset_px, anim.anchor_unit);
                self.zoom_anim = None;
            } else {
                let factor = 1.0 - (-18.0 * dt).exp();
                self.zoom += diff * factor;
                self.align_center_to_anchor(anim.anchor_offset_px, anim.anchor_unit);
                active = true;
            }
        }

        if self.coasting && !self.is_dragging {
            let speed = self.drag_velocity_px[0].hypot(self.drag_velocity_px[1]);
            if speed < 8.0 {
                self.coasting = false;
                self.drag_velocity_px = [0.0, 0.0];
            } else {
                self.pan_by_px([
                    (self.drag_velocity_px[0] * dt) as f32,
                    (self.drag_velocity_px[1] * dt) as f32,
                ]);
                let decay = (-6.5 * dt).exp();
                self.drag_velocity_px[0] *= decay;
                self.drag_velocity_px[1] *= decay;
                active = true;
            }
        }

        active
    }

    fn align_center_to_anchor(&mut self, offset_px: [f64; 2], anchor_unit: (f64, f64)) {
        let (sin_b, cos_b) = self.bearing_rad.sin_cos();
        let dx = offset_px[0] * cos_b + offset_px[1] * sin_b;
        let dy = -offset_px[0] * sin_b + offset_px[1] * cos_b;

        let world = self.world_px();
        let center_u = anchor_unit.0 - dx / world;
        let center_v = (anchor_unit.1 - dy / world).clamp(0.0, 1.0);

        let mut next = mercator::unit_to_lonlat(center_u, center_v);
        next.lon = mercator::wrap_lon(next.lon);
        next.lat = next.lat.clamp(-mercator::MAX_LAT, mercator::MAX_LAT);
        self.center = next;
    }

    /// Restaura enquadramento inicial sobre o Brasil e norte para cima.
    pub fn reset_view(&mut self) {
        self.center = DEFAULT_CENTER;
        self.zoom = DEFAULT_ZOOM;
        self.bearing_rad = 0.0;
        self.zoom_anim = None;
        self.coasting = false;
    }

    /// Alinha o mapa com o norte para cima.
    pub fn reset_north(&mut self) {
        self.bearing_rad = 0.0;
    }

    /// Centraliza o mapa em `target`, garantindo ao menos `min_zoom`.
    pub fn fly_to(&mut self, target: LonLat, min_zoom: f64) {
        self.center = LonLat::new(
            mercator::wrap_lon(target.lon),
            target.lat.clamp(-mercator::MAX_LAT, mercator::MAX_LAT),
        );
        self.zoom = self.zoom.max(min_zoom).clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom_anim = None;
        self.coasting = false;
    }

    /// Limites visíveis em unidades de `WebMercator`: `(left_u, top_v, right_u, bottom_v)`.
    #[must_use]
    pub fn visible_unit_bounds(&self) -> (f64, f64, f64, f64) {
        let [w, h] = self.viewport_px;
        let corners = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
        let mut left_u = f64::INFINITY;
        let mut right_u = f64::NEG_INFINITY;
        let mut top_v = f64::INFINITY;
        let mut bottom_v = f64::NEG_INFINITY;

        for corner in corners {
            let (u, v) = self.local_px_to_unit(corner);
            left_u = left_u.min(u);
            right_u = right_u.max(u);
            top_v = top_v.min(v);
            bottom_v = bottom_v.max(v);
        }

        (left_u, top_v, right_u, bottom_v)
    }

    /// Limites visíveis em graus `(min_lon, max_lon, min_lat, max_lat)` para a grade.
    #[must_use]
    pub fn visible_lonlat_bounds(&self) -> (f64, f64, f64, f64) {
        let (left_u, top_v, right_u, bottom_v) = self.visible_unit_bounds();
        let nw = mercator::unit_to_lonlat(left_u.clamp(0.0, 1.0), top_v.clamp(0.0, 1.0));
        let se = mercator::unit_to_lonlat(right_u.clamp(0.0, 1.0), bottom_v.clamp(0.0, 1.0));
        (
            nw.lon.clamp(-180.0, 180.0),
            se.lon.clamp(-180.0, 180.0),
            se.lat.clamp(-mercator::MAX_LAT, mercator::MAX_LAT),
            nw.lat.clamp(-mercator::MAX_LAT, mercator::MAX_LAT),
        )
    }

    /// Calcula o nível de zoom discreto e a lista de tiles visíveis para uma fonte.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn visible_tiles(&self, min_z: u8, max_z: u8) -> (u8, Vec<PositionedTile>) {
        let lo = min_z.min(max_z).min(rm_crs::MAX_TILE_ZOOM);
        let hi = max_z.min(rm_crs::MAX_TILE_ZOOM).max(lo);
        let target_z = (self.zoom.floor().clamp(f64::from(lo), f64::from(hi))) as u8;
        let (left_u, top_v, right_u, bottom_v) = self.visible_unit_bounds();
        let mut tiles = tile::visible_tiles(left_u, top_v, right_u, bottom_v, target_z);
        if tiles.len() > MAX_VISIBLE_TILES {
            tiles.truncate(MAX_VISIBLE_TILES);
        }
        (target_z, tiles)
    }

    /// Calcula rótulo e largura em pixels para a barra de escala gráfica.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn nice_scale_bar(&self) -> (String, f32) {
        let res = mercator::ground_resolution(self.center.lat, self.zoom, TILE_SIZE_PX).max(1e-6);
        let target_m = res * 110.0;
        let pow10 = 10.0_f64.powf(target_m.log10().floor());

        let mut best_m = pow10;
        let mut best_diff = f64::INFINITY;
        for factor in [1.0, 2.0, 5.0, 10.0] {
            let candidate_m = pow10 * factor;
            let px = candidate_m / res;
            let diff = (px - 110.0).abs();
            if diff < best_diff {
                best_diff = diff;
                best_m = candidate_m;
            }
        }

        let px = (best_m / res).clamp(40.0, 200.0) as f32;
        let label = if best_m >= 1000.0 {
            format!("{:.0} km", best_m / 1000.0)
        } else if best_m >= 1.0 {
            format!("{best_m:.0} m")
        } else {
            format!("{:.0} cm", best_m * 100.0)
        };
        (label, px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn screen_roundtrip_sem_rotacao() {
        let mut cam = Camera2D::default();
        cam.set_viewport_size(1000.0, 700.0);
        let ll = LonLat::new(-46.633_308, -23.550_520);
        let pos = cam.lonlat_to_local_px(ll);
        let back = cam.local_px_to_lonlat(pos);
        assert!(approx(back.lon, ll.lon, 1e-4));
        assert!(approx(back.lat, ll.lat, 1e-4));
    }

    #[test]
    fn screen_roundtrip_com_rotacao() {
        let mut cam = Camera2D {
            center: LonLat::new(-47.8822, -15.7942),
            zoom: 11.0,
            bearing_rad: 0.75,
            ..Default::default()
        };
        cam.set_viewport_size(900.0, 650.0);
        let ll = LonLat::new(-47.92, -15.81);
        let pos = cam.lonlat_to_local_px(ll);
        let back = cam.local_px_to_lonlat(pos);
        assert!(approx(back.lon, ll.lon, 1e-5));
        assert!(approx(back.lat, ll.lat, 1e-5));
    }

    #[test]
    fn zoom_animado_converge_mantendo_ancora() {
        let mut cam = Camera2D::default();
        cam.set_viewport_size(1280.0, 800.0);
        let anchor = [840.0, 260.0];
        let before = cam.local_px_to_lonlat(anchor);
        cam.zoom_around_animated(anchor, 2.0);
        for _ in 0..80 {
            cam.step(0.016);
        }
        assert!(approx(cam.zoom, DEFAULT_ZOOM + 2.0, 1e-2));
        let after = cam.local_px_to_lonlat(anchor);
        assert!(approx(before.lon, after.lon, 1e-3));
        assert!(approx(before.lat, after.lat, 1e-3));
    }

    #[test]
    fn inercia_desacelera_ate_parar() {
        let mut cam = Camera2D::default();
        cam.begin_drag();
        cam.drag_by([18.0, -9.0], 0.016);
        cam.end_drag();
        let mut steps = 0;
        while cam.step(0.016) {
            steps += 1;
            assert!(steps < 200, "inércia deve parar rapidamente");
        }
        assert!(steps > 0);
    }

    #[test]
    fn barra_de_escala_razoavel() {
        let cam = Camera2D::default();
        let (label, px) = cam.nice_scale_bar();
        assert_ne!(label, "");
        assert!((40.0..=200.0).contains(&px));
        assert!(label.ends_with("km") || label.ends_with('m'));
    }

    #[test]
    fn overzoom_acima_do_max_zoom_da_fonte() {
        let mut cam = Camera2D {
            center: LonLat::new(-46.6333, -23.5505),
            zoom: 23.0,
            ..Default::default()
        };
        cam.set_viewport_size(1280.0, 800.0);
        assert!((cam.zoom() - 23.0).abs() < 1e-6);

        let (z, tiles) = cam.visible_tiles(0, 19);
        assert_eq!(z, 19);
        assert_ne!(tiles.len(), 0);

        let (scale_label, px) = cam.nice_scale_bar();
        assert_ne!(scale_label, "");
        assert!((40.0..=200.0).contains(&px));
    }
}
