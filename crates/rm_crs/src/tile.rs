//! Coordenadas e matemática de grade de tiles XYZ/TMS.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Nível máximo de zoom suportado para tiles.
pub const MAX_TILE_ZOOM: u8 = 22;

/// Coordenada discreta de um tile na pirâmide Web Mercator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TileCoord {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

/// Tile posicionado no espaço contínuo (suporta repetição horizontal em `±180°`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionedTile {
    pub coord: TileCoord,
    /// Deslocamento inteiro do mundo em X (`0` no mundo principal, `-1` à oeste, `+1` à leste).
    pub wrap_x: i32,
}

impl TileCoord {
    /// Cria uma coordenada de tile.
    #[must_use]
    pub const fn new(z: u8, x: u32, y: u32) -> Self {
        Self { z, x, y }
    }

    /// Quantidade de tiles por eixo no nível `z` (`2^z`).
    #[must_use]
    pub const fn grid_size(z: u8) -> u32 {
        let clamped = if z > MAX_TILE_ZOOM { MAX_TILE_ZOOM } else { z };
        1u32 << clamped
    }

    /// Limites do tile em coordenadas unitárias de `WebMercator`:
    /// `(left_u, top_v, right_u, bottom_v)` dentro de `[0, 1]`.
    #[must_use]
    pub fn unit_bounds(self) -> (f64, f64, f64, f64) {
        let n = f64::from(Self::grid_size(self.z));
        let inv = 1.0 / n;
        let left_u = f64::from(self.x) * inv;
        let top_v = f64::from(self.y) * inv;
        let right_u = f64::from(self.x + 1) * inv;
        let bottom_v = f64::from(self.y + 1) * inv;
        (left_u, top_v, right_u, bottom_v)
    }

    /// Tile pai (`z - 1`), ou `None` se `z == 0`.
    #[must_use]
    pub const fn parent(self) -> Option<Self> {
        if self.z == 0 {
            None
        } else {
            Some(Self {
                z: self.z - 1,
                x: self.x / 2,
                y: self.y / 2,
            })
        }
    }

    /// Sub-retângulo UV `[left_u, top_v, right_u, bottom_v]` que `self` ocupa
    /// dentro da textura de `ancestor`. Retorna `None` se `ancestor` não for ancestral de `self`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn uv_subrect_in_ancestor(self, ancestor: Self) -> Option<[f32; 4]> {
        if ancestor.z > self.z {
            return None;
        }
        let dz = u32::from(self.z - ancestor.z);
        if dz > u32::from(MAX_TILE_ZOOM) {
            return None;
        }
        if (self.x >> dz) != ancestor.x || (self.y >> dz) != ancestor.y {
            return None;
        }
        let span = 1u32 << dz;
        let rel_col = self.x - (ancestor.x << dz);
        let rel_row = self.y - (ancestor.y << dz);
        let inv = 1.0 / f64::from(span);
        Some([
            (f64::from(rel_col) * inv) as f32,
            (f64::from(rel_row) * inv) as f32,
            (f64::from(rel_col + 1) * inv) as f32,
            (f64::from(rel_row + 1) * inv) as f32,
        ])
    }

    /// Coordenada Y na convenção TMS (origem no canto sudoeste).
    #[must_use]
    pub const fn tms_y(self) -> u32 {
        (Self::grid_size(self.z) - 1) - self.y
    }
}

/// Calcula os tiles visíveis para um retângulo em unidades de `WebMercator`,
/// ordenados do centro da vista para as bordas.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn visible_tiles(
    left_u: f64,
    top_v: f64,
    right_u: f64,
    bottom_v: f64,
    z: u8,
) -> Vec<PositionedTile> {
    let grid = TileCoord::grid_size(z);
    let grid_f = f64::from(grid);
    let grid_i = i64::from(grid);

    let clamped_top = top_v.clamp(0.0, 1.0 - 1e-12);
    let clamped_bottom = bottom_v.clamp(0.0, 1.0 - 1e-12);
    if clamped_bottom < clamped_top || right_u < left_u {
        return Vec::new();
    }

    let col_start = (left_u * grid_f).floor() as i64;
    let col_end = ((right_u * grid_f).ceil() as i64 - 1).max(col_start);
    let row_start = ((clamped_top * grid_f).floor() as i64).clamp(0, grid_i - 1);
    let row_end = ((clamped_bottom * grid_f).ceil() as i64 - 1).clamp(row_start, grid_i - 1);

    let center_col = f64::midpoint(left_u, right_u) * grid_f - 0.5;
    let center_row = f64::midpoint(clamped_top, clamped_bottom) * grid_f - 0.5;

    let count = ((col_end - col_start + 1) * (row_end - row_start + 1)).max(0) as usize;
    let mut result: Vec<(f64, PositionedTile)> = Vec::with_capacity(count.min(512));

    for row in row_start..=row_end {
        for col in col_start..=col_end {
            let wrap_x = col.div_euclid(grid_i) as i32;
            let x = col.rem_euclid(grid_i) as u32;
            let y = row as u32;
            let dx = (col as f64) - center_col;
            let dy = (row as f64) - center_row;
            let dist_sq = dx * dx + dy * dy;
            result.push((
                dist_sq,
                PositionedTile {
                    coord: TileCoord::new(z, x, y),
                    wrap_x,
                },
            ));
        }
    }

    result.sort_by(|a, b| a.0.total_cmp(&b.0));
    result.into_iter().map(|(_, tile)| tile).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limites_zoom_zero_e_dois() {
        assert_eq!(TileCoord::new(0, 0, 0).unit_bounds(), (0.0, 0.0, 1.0, 1.0));
        let (l, t, r, b) = TileCoord::new(2, 1, 2).unit_bounds();
        assert!((l - 0.25).abs() < 1e-12);
        assert!((t - 0.50).abs() < 1e-12);
        assert!((r - 0.50).abs() < 1e-12);
        assert!((b - 0.75).abs() < 1e-12);
    }

    #[test]
    fn pai_e_subretangulo_uv() {
        let leaf = TileCoord::new(4, 9, 14);
        let p1 = leaf.parent().expect("z=4 tem pai");
        assert_eq!(p1, TileCoord::new(3, 4, 7));
        let p2 = p1.parent().expect("z=3 tem pai");
        assert_eq!(p2, TileCoord::new(2, 2, 3));

        let uv_same = leaf.uv_subrect_in_ancestor(leaf).expect("mesmo tile");
        assert_eq!(uv_same, [0.0, 0.0, 1.0, 1.0]);

        let uv_p1 = leaf.uv_subrect_in_ancestor(p1).expect("pai direto");
        assert_eq!(uv_p1, [0.5, 0.0, 1.0, 0.5]);

        let uv_p2 = leaf.uv_subrect_in_ancestor(p2).expect("avô");
        assert_eq!(uv_p2, [0.25, 0.5, 0.5, 0.75]);

        assert!(
            leaf.uv_subrect_in_ancestor(TileCoord::new(3, 5, 7))
                .is_none()
        );
        assert!(p1.uv_subrect_in_ancestor(leaf).is_none());
    }

    #[test]
    fn subretangulo_uv_overzoom_grande_dz() {
        // Overzoom: folha em z=19, ancestral em z=0 (dz=19). O sub-retângulo UV deve
        // mapear a porção mínima da folha dentro do tile raiz.
        let leaf = TileCoord::new(19, 100_000, 50_000);
        let root = TileCoord::new(0, 0, 0);
        let uv = leaf
            .uv_subrect_in_ancestor(root)
            .expect("raiz é ancestral de qualquer tile");
        // Cada componente em [0, 1] e o retângulo não é vazio.
        assert!(uv[0] >= 0.0 && uv[0] < uv[2]);
        assert!(uv[1] >= 0.0 && uv[1] < uv[3]);
        assert!(uv[2] <= 1.0 && uv[3] <= 1.0);

        // Mesmo tile (dz=0) deve ser identidade.
        let uv_same = leaf.uv_subrect_in_ancestor(leaf).expect("mesmo tile");
        assert_eq!(uv_same, [0.0, 0.0, 1.0, 1.0]);

        // Ancestral com z maior que a folha deve retornar None.
        assert!(
            leaf.uv_subrect_in_ancestor(TileCoord::new(20, 0, 0))
                .is_none()
        );
    }

    #[test]
    fn conversao_tms_y() {
        assert_eq!(TileCoord::new(0, 0, 0).tms_y(), 0);
        assert_eq!(TileCoord::new(2, 1, 0).tms_y(), 3);
        assert_eq!(TileCoord::new(2, 1, 3).tms_y(), 0);
    }

    #[test]
    fn visible_tiles_cruza_antimeridiano() {
        let tiles = visible_tiles(-0.1, 0.2, 0.2, 0.4, 2);
        assert!(tiles.iter().any(|t| t.wrap_x == -1 && t.coord.x == 3));
        assert!(tiles.iter().any(|t| t.wrap_x == 0 && t.coord.x == 0));
        assert!(tiles.iter().all(|t| t.coord.z == 2 && t.coord.y < 4));
    }
}
