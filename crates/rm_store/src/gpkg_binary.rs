//! Codificação e decodificação do formato `OGC GeoPackage Binary (GPB)` + `WKB`.

use geo_types::{
    Coord, Geometry, GeometryCollection, LineString, MultiLineString, MultiPoint, MultiPolygon,
    Point, Polygon,
};
use thiserror::Error;

const GPB_MAGIC: [u8; 2] = *b"GP";
const DEFAULT_SRS_WGS84: i32 = 4326;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GpkgBinaryError {
    #[error("Cabeçalho GeoPackage Binary inválido ou truncado.")]
    InvalidHeader,
    #[error("Buffer WKB truncado ou malformado.")]
    TruncatedWkb,
    #[error("Tipo de geometria WKB não suportado: {0}.")]
    UnsupportedGeometryType(u32),
}

/// Codifica uma `Geometry<f64>` (WGS84) no formato padrão `GeoPackage Binary (GPB)`.
#[must_use]
pub fn encode_gpkg_geometry(geom: &Geometry<f64>) -> Vec<u8> {
    let bbox = geometry_bbox(geom);
    let has_env = bbox.is_some();
    // bit 0 = 1 (little-endian), bits 1..3 = envelope (1 se 2D, 0 se vazio), bit 4 = empty
    let flags: u8 = if has_env { 0b0000_0011 } else { 0b0001_0001 };

    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&GPB_MAGIC);
    out.push(0); // versão 0
    out.push(flags);
    out.extend_from_slice(&DEFAULT_SRS_WGS84.to_le_bytes());

    if let Some([min_x, max_x, min_y, max_y]) = bbox {
        out.extend_from_slice(&min_x.to_le_bytes());
        out.extend_from_slice(&max_x.to_le_bytes());
        out.extend_from_slice(&min_y.to_le_bytes());
        out.extend_from_slice(&max_y.to_le_bytes());
    }

    encode_wkb(geom, &mut out);
    out
}

/// Decodifica bytes `GeoPackage Binary (GPB)` retornando `(srs_id, geometry_opcional)`.
pub fn decode_gpkg_geometry_with_srid(
    bytes: &[u8],
) -> Result<(i32, Option<Geometry<f64>>), GpkgBinaryError> {
    if bytes.len() < 8 || bytes[0..2] != GPB_MAGIC || bytes[2] != 0 {
        return Err(GpkgBinaryError::InvalidHeader);
    }
    let flags = bytes[3];
    let gpb_le = (flags & 0x01) != 0;
    let srid_bytes: [u8; 4] = bytes[4..8]
        .try_into()
        .map_err(|_| GpkgBinaryError::InvalidHeader)?;
    let srs_id = if gpb_le {
        i32::from_le_bytes(srid_bytes)
    } else {
        i32::from_be_bytes(srid_bytes)
    };
    let is_empty = (flags & 0x10) != 0;
    let env_indicator = (flags >> 1) & 0x07;
    let env_floats = match env_indicator {
        0 => 0,
        1 => 4,
        2 | 3 => 6,
        4 => 8,
        _ => return Err(GpkgBinaryError::InvalidHeader),
    };
    let wkb_offset = 8 + env_floats * 8;
    if is_empty {
        return Ok((srs_id, None));
    }
    if bytes.len() <= wkb_offset {
        return Err(GpkgBinaryError::InvalidHeader);
    }
    let (geom, _) = decode_wkb(&bytes[wkb_offset..])?;
    Ok((srs_id, Some(geom)))
}

/// Decodifica bytes `GeoPackage Binary (GPB)` para `Geometry<f64>`.
pub fn decode_gpkg_geometry(bytes: &[u8]) -> Result<Geometry<f64>, GpkgBinaryError> {
    let (_, geom) = decode_gpkg_geometry_with_srid(bytes)?;
    Ok(geom.unwrap_or_else(|| Geometry::GeometryCollection(GeometryCollection::default())))
}

fn encode_wkb(geom: &Geometry<f64>, out: &mut Vec<u8>) {
    out.push(1); // little-endian
    match geom {
        Geometry::Point(pt) => {
            out.extend_from_slice(&1u32.to_le_bytes());
            write_coord(pt.0, out);
        }
        Geometry::Line(line) => {
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&2u32.to_le_bytes());
            write_coord(line.start, out);
            write_coord(line.end, out);
        }
        Geometry::LineString(ls) => {
            out.extend_from_slice(&2u32.to_le_bytes());
            write_coords(&ls.0, out);
        }
        Geometry::Polygon(poly) => {
            out.extend_from_slice(&3u32.to_le_bytes());
            write_polygon_body(poly, out);
        }
        Geometry::Rect(rect) => {
            out.extend_from_slice(&3u32.to_le_bytes());
            write_polygon_body(&rect.to_polygon(), out);
        }
        Geometry::Triangle(tri) => {
            out.extend_from_slice(&3u32.to_le_bytes());
            write_polygon_body(&tri.to_polygon(), out);
        }
        Geometry::MultiPoint(mp) => {
            out.extend_from_slice(&4u32.to_le_bytes());
            write_u32(mp.0.len(), out);
            for pt in &mp.0 {
                out.push(1);
                out.extend_from_slice(&1u32.to_le_bytes());
                write_coord(pt.0, out);
            }
        }
        Geometry::MultiLineString(mls) => {
            out.extend_from_slice(&5u32.to_le_bytes());
            write_u32(mls.0.len(), out);
            for ls in &mls.0 {
                out.push(1);
                out.extend_from_slice(&2u32.to_le_bytes());
                write_coords(&ls.0, out);
            }
        }
        Geometry::MultiPolygon(mp) => {
            out.extend_from_slice(&6u32.to_le_bytes());
            write_u32(mp.0.len(), out);
            for poly in &mp.0 {
                out.push(1);
                out.extend_from_slice(&3u32.to_le_bytes());
                write_polygon_body(poly, out);
            }
        }
        Geometry::GeometryCollection(gc) => {
            out.extend_from_slice(&7u32.to_le_bytes());
            write_u32(gc.0.len(), out);
            for sub in &gc.0 {
                encode_wkb(sub, out);
            }
        }
    }
}

fn write_polygon_body(poly: &Polygon<f64>, out: &mut Vec<u8>) {
    let ring_count = 1 + poly.interiors().len();
    write_u32(ring_count, out);
    write_coords(&poly.exterior().0, out);
    for hole in poly.interiors() {
        write_coords(&hole.0, out);
    }
}

fn write_coords(coords: &[Coord<f64>], out: &mut Vec<u8>) {
    write_u32(coords.len(), out);
    for &c in coords {
        write_coord(c, out);
    }
}

fn write_coord(c: Coord<f64>, out: &mut Vec<u8>) {
    out.extend_from_slice(&c.x.to_le_bytes());
    out.extend_from_slice(&c.y.to_le_bytes());
}

#[allow(clippy::cast_possible_truncation)]
fn write_u32(val: usize, out: &mut Vec<u8>) {
    out.extend_from_slice(&(val as u32).to_le_bytes());
}

fn decode_wkb(buf: &[u8]) -> Result<(Geometry<f64>, usize), GpkgBinaryError> {
    let mut r = WkbReader { buf, pos: 0 };
    let geom = r.read_geometry()?;
    Ok((geom, r.pos))
}

struct WkbReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl WkbReader<'_> {
    fn read_u8(&mut self) -> Result<u8, GpkgBinaryError> {
        let b = *self
            .buf
            .get(self.pos)
            .ok_or(GpkgBinaryError::TruncatedWkb)?;
        self.pos += 1;
        Ok(b)
    }

    fn read_u32(&mut self, le: bool) -> Result<u32, GpkgBinaryError> {
        let slice = self
            .buf
            .get(self.pos..self.pos + 4)
            .ok_or(GpkgBinaryError::TruncatedWkb)?;
        self.pos += 4;
        let arr: [u8; 4] = slice
            .try_into()
            .map_err(|_| GpkgBinaryError::TruncatedWkb)?;
        Ok(if le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    }

    fn read_f64(&mut self, le: bool) -> Result<f64, GpkgBinaryError> {
        let slice = self
            .buf
            .get(self.pos..self.pos + 8)
            .ok_or(GpkgBinaryError::TruncatedWkb)?;
        self.pos += 8;
        let arr: [u8; 8] = slice
            .try_into()
            .map_err(|_| GpkgBinaryError::TruncatedWkb)?;
        Ok(if le {
            f64::from_le_bytes(arr)
        } else {
            f64::from_be_bytes(arr)
        })
    }

    fn read_coord(
        &mut self,
        le: bool,
        has_z: bool,
        has_m: bool,
    ) -> Result<Coord<f64>, GpkgBinaryError> {
        let x = self.read_f64(le)?;
        let y = self.read_f64(le)?;
        if has_z {
            let _ = self.read_f64(le)?;
        }
        if has_m {
            let _ = self.read_f64(le)?;
        }
        Ok(Coord { x, y })
    }

    fn read_coords(
        &mut self,
        le: bool,
        has_z: bool,
        has_m: bool,
    ) -> Result<Vec<Coord<f64>>, GpkgBinaryError> {
        let count = self.read_u32(le)? as usize;
        let mut out = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            out.push(self.read_coord(le, has_z, has_m)?);
        }
        Ok(out)
    }

    fn read_polygon(
        &mut self,
        le: bool,
        has_z: bool,
        has_m: bool,
    ) -> Result<Polygon<f64>, GpkgBinaryError> {
        let ring_count = self.read_u32(le)? as usize;
        if ring_count == 0 {
            return Ok(Polygon::new(LineString::new(Vec::new()), Vec::new()));
        }
        let ext = LineString::new(self.read_coords(le, has_z, has_m)?);
        let mut holes = Vec::with_capacity(ring_count.saturating_sub(1));
        for _ in 1..ring_count {
            holes.push(LineString::new(self.read_coords(le, has_z, has_m)?));
        }
        Ok(Polygon::new(ext, holes))
    }

    fn read_geometry(&mut self) -> Result<Geometry<f64>, GpkgBinaryError> {
        let le = self.read_u8()? != 0;
        let raw_type = self.read_u32(le)?;

        // Suporta flags EWKB (0x80000000/0x40000000/0x20000000) e códigos ISO (1000/2000/3000).
        let has_ewkb_z = (raw_type & 0x8000_0000) != 0;
        let has_ewkb_m = (raw_type & 0x4000_0000) != 0;
        let has_ewkb_srid = (raw_type & 0x2000_0000) != 0;
        if has_ewkb_srid {
            let _ = self.read_u32(le)?;
        }
        let iso = raw_type & 0x0FFF_FFFF;
        let base = iso % 1000;
        let iso_dim = iso / 1000;
        let has_z = has_ewkb_z || iso_dim == 1 || iso_dim == 3;
        let has_m = has_ewkb_m || iso_dim == 2 || iso_dim == 3;

        match base {
            1 => {
                let c = self.read_coord(le, has_z, has_m)?;
                Ok(Geometry::Point(Point::from(c)))
            }
            2 => {
                let coords = self.read_coords(le, has_z, has_m)?;
                Ok(Geometry::LineString(LineString::new(coords)))
            }
            3 => Ok(Geometry::Polygon(self.read_polygon(le, has_z, has_m)?)),
            4 => {
                let n = self.read_u32(le)? as usize;
                let mut pts = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    if let Geometry::Point(pt) = self.read_geometry()? {
                        pts.push(pt);
                    }
                }
                Ok(Geometry::MultiPoint(MultiPoint::new(pts)))
            }
            5 => {
                let n = self.read_u32(le)? as usize;
                let mut lines = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    if let Geometry::LineString(ls) = self.read_geometry()? {
                        lines.push(ls);
                    }
                }
                Ok(Geometry::MultiLineString(MultiLineString::new(lines)))
            }
            6 => {
                let n = self.read_u32(le)? as usize;
                let mut polys = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    if let Geometry::Polygon(p) = self.read_geometry()? {
                        polys.push(p);
                    }
                }
                Ok(Geometry::MultiPolygon(MultiPolygon::new(polys)))
            }
            7 => {
                let n = self.read_u32(le)? as usize;
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    items.push(self.read_geometry()?);
                }
                Ok(Geometry::GeometryCollection(GeometryCollection::new_from(
                    items,
                )))
            }
            other => Err(GpkgBinaryError::UnsupportedGeometryType(other)),
        }
    }
}

/// Retorna `[min_x, max_x, min_y, max_y]` para o envelope GPB.
#[must_use]
pub fn geometry_bbox(geom: &Geometry<f64>) -> Option<[f64; 4]> {
    let mut acc = BboxAcc::default();
    acc.visit_geom(geom);
    acc.finish()
}

#[derive(Default)]
struct BboxAcc {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
    any: bool,
}

impl BboxAcc {
    fn push_coord(&mut self, c: Coord<f64>) {
        if self.any {
            self.min_x = self.min_x.min(c.x);
            self.max_x = self.max_x.max(c.x);
            self.min_y = self.min_y.min(c.y);
            self.max_y = self.max_y.max(c.y);
        } else {
            self.min_x = c.x;
            self.max_x = c.x;
            self.min_y = c.y;
            self.max_y = c.y;
            self.any = true;
        }
    }

    fn visit_geom(&mut self, geom: &Geometry<f64>) {
        match geom {
            Geometry::Point(p) => self.push_coord(p.0),
            Geometry::Line(l) => {
                self.push_coord(l.start);
                self.push_coord(l.end);
            }
            Geometry::LineString(ls) => ls.0.iter().for_each(|&c| self.push_coord(c)),
            Geometry::Polygon(p) => p.exterior().0.iter().for_each(|&c| self.push_coord(c)),
            Geometry::Rect(r) => {
                self.push_coord(r.min());
                self.push_coord(r.max());
            }
            Geometry::Triangle(t) => {
                self.push_coord(t.v1());
                self.push_coord(t.v2());
                self.push_coord(t.v3());
            }
            Geometry::MultiPoint(mp) => mp.0.iter().for_each(|p| self.push_coord(p.0)),
            Geometry::MultiLineString(mls) => mls
                .0
                .iter()
                .flat_map(|ls| ls.0.iter())
                .for_each(|&c| self.push_coord(c)),
            Geometry::MultiPolygon(mp) => {
                mp.0.iter()
                    .flat_map(|p| p.exterior().0.iter())
                    .for_each(|&c| self.push_coord(c));
            }
            Geometry::GeometryCollection(gc) => gc.0.iter().for_each(|g| self.visit_geom(g)),
        }
    }

    fn finish(self) -> Option<[f64; 4]> {
        self.any
            .then_some([self.min_x, self.max_x, self.min_y, self.max_y])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_types::coord;

    #[test]
    fn roundtrip_todos_os_tipos_gpb() {
        let samples = vec![
            Geometry::Point(Point::new(-46.633, -23.550)),
            Geometry::LineString(LineString::from(vec![
                coord! { x: -47.0, y: -23.0 },
                coord! { x: -46.0, y: -22.5 },
            ])),
            Geometry::Polygon(Polygon::new(
                LineString::from(vec![
                    coord! { x: 0.0, y: 0.0 },
                    coord! { x: 10.0, y: 0.0 },
                    coord! { x: 10.0, y: 10.0 },
                    coord! { x: 0.0, y: 10.0 },
                    coord! { x: 0.0, y: 0.0 },
                ]),
                vec![LineString::from(vec![
                    coord! { x: 2.0, y: 2.0 },
                    coord! { x: 4.0, y: 2.0 },
                    coord! { x: 4.0, y: 4.0 },
                    coord! { x: 2.0, y: 2.0 },
                ])],
            )),
            Geometry::MultiPoint(MultiPoint::new(vec![
                Point::new(1.0, 2.0),
                Point::new(3.0, 4.0),
            ])),
            Geometry::MultiLineString(MultiLineString::new(vec![LineString::from(vec![
                coord! { x: 0.0, y: 0.0 },
                coord! { x: 1.0, y: 1.0 },
            ])])),
            Geometry::MultiPolygon(MultiPolygon::new(vec![Polygon::new(
                LineString::from(vec![
                    coord! { x: -1.0, y: -1.0 },
                    coord! { x: 1.0, y: -1.0 },
                    coord! { x: 1.0, y: 1.0 },
                    coord! { x: -1.0, y: -1.0 },
                ]),
                vec![],
            )])),
            Geometry::GeometryCollection(GeometryCollection::new_from(vec![Geometry::Point(
                Point::new(5.0, 6.0),
            )])),
        ];

        for geom in samples {
            let encoded = encode_gpkg_geometry(&geom);
            assert_eq!(&encoded[0..2], b"GP");
            let decoded = decode_gpkg_geometry(&encoded).expect("decodifica");
            assert_eq!(decoded, geom);
        }
    }
}
