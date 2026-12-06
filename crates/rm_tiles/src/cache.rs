//! Cache persistente de tiles em `SQLite` com política LRU e suporte a `ETag`.

use rm_crs::TileCoord;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs;
use std::path::Path;
use thiserror::Error;

/// Limite padrão do cache offline: 5 GB.
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Estatísticas atuais do cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    pub tile_count: u64,
    pub total_bytes: u64,
}

/// Entrada retornada em um acerto de cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedTile {
    pub data: Vec<u8>,
    pub etag: Option<String>,
}

/// Erros do banco de cache `SQLite`.
#[derive(Debug, Error)]
pub enum CacheError {
    #[error("Erro de E/S no cache: {0}")]
    Io(#[from] std::io::Error),
    #[error("Erro no banco SQLite de cache: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Armazenamento local LRU de tiles sem expiração automática por tempo.
pub struct TileCache {
    conn: Connection,
    stats: CacheStats,
}

impl TileCache {
    /// Abre (ou cria) o arquivo `SQLite` em `path`.
    pub fn open(path: &Path) -> Result<Self, CacheError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Abre um cache em memória (para testes unitários e execução isolada).
    pub fn open_in_memory() -> Result<Self, CacheError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, CacheError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS tiles (
                 source_id   TEXT NOT NULL,
                 z           INTEGER NOT NULL,
                 x           INTEGER NOT NULL,
                 y           INTEGER NOT NULL,
                 data        BLOB NOT NULL,
                 etag        TEXT,
                 last_access INTEGER NOT NULL,
                 bytes       INTEGER NOT NULL,
                 PRIMARY KEY (source_id, z, x, y)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS idx_tiles_last_access ON tiles(last_access);
             CREATE TABLE IF NOT EXISTS imagery_metadata (
                 cache_key  TEXT PRIMARY KEY,
                 json       TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS kv_cache (
                 key        TEXT PRIMARY KEY,
                 value      TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );",
        )?;

        let stats = query_stats(&conn)?;
        Ok(Self { conn, stats })
    }

    /// Estatísticas em memória atualizadas a cada escrita/despejo.
    #[must_use]
    pub const fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Consulta um tile no cache e atualiza `last_access`.
    pub fn get(
        &mut self,
        source_id: &str,
        coord: TileCoord,
        now_secs: i64,
    ) -> Result<Option<CachedTile>, CacheError> {
        let found: Option<(Vec<u8>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT data, etag FROM tiles WHERE source_id = ?1 AND z = ?2 AND x = ?3 AND y = ?4",
                params![source_id, i64::from(coord.z), i64::from(coord.x), i64::from(coord.y)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        if found.is_some() {
            self.conn.execute(
                "UPDATE tiles SET last_access = ?1 WHERE source_id = ?2 AND z = ?3 AND x = ?4 AND y = ?5",
                params![
                    now_secs,
                    source_id,
                    i64::from(coord.z),
                    i64::from(coord.x),
                    i64::from(coord.y)
                ],
            )?;
        }

        Ok(found.map(|(data, etag)| CachedTile { data, etag }))
    }

    /// Atualiza apenas `last_access` (usado em resposta `304 Not Modified`).
    pub fn touch(
        &mut self,
        source_id: &str,
        coord: TileCoord,
        now_secs: i64,
    ) -> Result<(), CacheError> {
        self.conn.execute(
            "UPDATE tiles SET last_access = ?1 WHERE source_id = ?2 AND z = ?3 AND x = ?4 AND y = ?5",
            params![
                now_secs,
                source_id,
                i64::from(coord.z),
                i64::from(coord.x),
                i64::from(coord.y)
            ],
        )?;
        Ok(())
    }

    /// Grava ou atualiza um tile no cache e aplica despejo LRU se ultrapassar `max_bytes`.
    /// Retorna quantos tiles foram removidos no despejo.
    #[allow(clippy::cast_possible_wrap)]
    pub fn put(
        &mut self,
        source_id: &str,
        coord: TileCoord,
        data: &[u8],
        etag: Option<&str>,
        now_secs: i64,
        max_bytes: u64,
    ) -> Result<usize, CacheError> {
        let new_bytes = data.len() as u64;
        let tx = self.conn.transaction()?;
        let old_bytes: Option<i64> = tx
            .query_row(
                "SELECT bytes FROM tiles WHERE source_id = ?1 AND z = ?2 AND x = ?3 AND y = ?4",
                params![
                    source_id,
                    i64::from(coord.z),
                    i64::from(coord.x),
                    i64::from(coord.y)
                ],
                |row| row.get(0),
            )
            .optional()?;

        tx.execute(
            "INSERT INTO tiles (source_id, z, x, y, data, etag, last_access, bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (source_id, z, x, y) DO UPDATE SET
                 data = excluded.data,
                 etag = excluded.etag,
                 last_access = excluded.last_access,
                 bytes = excluded.bytes",
            params![
                source_id,
                i64::from(coord.z),
                i64::from(coord.x),
                i64::from(coord.y),
                data,
                etag,
                now_secs,
                new_bytes as i64
            ],
        )?;
        tx.commit()?;

        if let Some(prev) = old_bytes {
            self.stats.total_bytes = self
                .stats
                .total_bytes
                .saturating_sub(prev.max(0).cast_unsigned())
                .saturating_add(new_bytes);
        } else {
            self.stats.tile_count = self.stats.tile_count.saturating_add(1);
            self.stats.total_bytes = self.stats.total_bytes.saturating_add(new_bytes);
        }

        self.enforce_limit(max_bytes)
    }

    /// Aplica despejo LRU em lote até ficar abaixo de 95% de `max_bytes`.
    pub fn enforce_limit(&mut self, max_bytes: u64) -> Result<usize, CacheError> {
        if self.stats.total_bytes <= max_bytes {
            return Ok(0);
        }

        let target_bytes = (max_bytes.saturating_mul(95)) / 100;
        let mut removed = 0usize;
        let tx = self.conn.transaction()?;

        while self.stats.total_bytes > target_bytes {
            let batch: Vec<(String, i64, i64, i64, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT source_id, z, x, y, bytes FROM tiles ORDER BY last_access ASC LIMIT 128",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };

            if batch.is_empty() {
                break;
            }

            {
                let mut del = tx.prepare(
                    "DELETE FROM tiles WHERE source_id = ?1 AND z = ?2 AND x = ?3 AND y = ?4",
                )?;
                for (src, z, x, y, bytes) in batch {
                    if self.stats.total_bytes <= target_bytes {
                        break;
                    }
                    del.execute(params![src, z, x, y])?;
                    self.stats.total_bytes = self
                        .stats
                        .total_bytes
                        .saturating_sub(bytes.max(0).cast_unsigned());
                    self.stats.tile_count = self.stats.tile_count.saturating_sub(1);
                    removed += 1;
                }
            }
        }

        tx.commit()?;
        Ok(removed)
    }

    /// Remove todos os tiles armazenados no cache.
    pub fn clear_all(&mut self) -> Result<(), CacheError> {
        self.conn.execute("DELETE FROM tiles", [])?;
        self.stats = CacheStats::default();
        Ok(())
    }

    /// Remove um único tile inválido/placeholder do cache.
    pub fn delete(&mut self, source_id: &str, coord: TileCoord) -> Result<(), CacheError> {
        let old_bytes: Option<i64> = self
            .conn
            .query_row(
                "SELECT bytes FROM tiles WHERE source_id = ?1 AND z = ?2 AND x = ?3 AND y = ?4",
                params![
                    source_id,
                    i64::from(coord.z),
                    i64::from(coord.x),
                    i64::from(coord.y)
                ],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(prev) = old_bytes {
            self.conn.execute(
                "DELETE FROM tiles WHERE source_id = ?1 AND z = ?2 AND x = ?3 AND y = ?4",
                params![
                    source_id,
                    i64::from(coord.z),
                    i64::from(coord.x),
                    i64::from(coord.y)
                ],
            )?;
            self.stats.tile_count = self.stats.tile_count.saturating_sub(1);
            self.stats.total_bytes = self
                .stats
                .total_bytes
                .saturating_sub(prev.max(0).cast_unsigned());
        }
        Ok(())
    }

    /// Lê metadados de imagem cacheados para uma chave espacial.
    pub fn get_imagery_metadata(&self, cache_key: &str) -> Result<Option<String>, CacheError> {
        self.conn
            .query_row(
                "SELECT json FROM imagery_metadata WHERE cache_key = ?1",
                params![cache_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(CacheError::from)
    }

    /// Salva metadados de imagem consultados para disponibilidade offline.
    pub fn put_imagery_metadata(
        &mut self,
        cache_key: &str,
        json: &str,
        now_secs: i64,
    ) -> Result<(), CacheError> {
        self.conn.execute(
            "INSERT INTO imagery_metadata (cache_key, json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (cache_key) DO UPDATE SET
                 json = excluded.json,
                 updated_at = excluded.updated_at",
            params![cache_key, json, now_secs],
        )?;
        Ok(())
    }

    /// Lê um valor JSON cacheado por chave (`waybackconfig.json`, etc.).
    pub fn get_kv(&self, key: &str) -> Result<Option<String>, CacheError> {
        self.conn
            .query_row(
                "SELECT value FROM kv_cache WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(CacheError::from)
    }

    /// Salva um valor JSON no cache chave-valor.
    pub fn put_kv(&mut self, key: &str, value: &str, now_secs: i64) -> Result<(), CacheError> {
        self.conn.execute(
            "INSERT INTO kv_cache (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE SET
                 value = excluded.value,
                 updated_at = excluded.updated_at",
            params![key, value, now_secs],
        )?;
        Ok(())
    }
}

fn query_stats(conn: &Connection) -> Result<CacheStats, rusqlite::Error> {
    conn.query_row(
        "SELECT COALESCE(SUM(bytes), 0), COUNT(*) FROM tiles",
        [],
        |row| {
            let total_bytes: i64 = row.get(0)?;
            let tile_count: i64 = row.get(1)?;
            Ok(CacheStats {
                tile_count: tile_count.max(0).cast_unsigned(),
                total_bytes: total_bytes.max(0).cast_unsigned(),
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_e_despejo_lru() {
        let mut cache = TileCache::open_in_memory().expect("abrir em memória");
        let a = TileCoord::new(1, 0, 0);
        let b = TileCoord::new(1, 0, 1);
        let c = TileCoord::new(1, 1, 0);

        cache
            .put("src", a, &[1; 100], Some("\"e1\""), 10, 250)
            .expect("put a");
        cache
            .put("src", b, &[2; 100], None, 20, 250)
            .expect("put b");

        // Ler `a` atualiza `last_access` para 30, tornando `b` (20) o mais antigo.
        let got_a = cache.get("src", a, 30).expect("get a").expect("existe");
        assert_eq!(got_a.etag.as_deref(), Some("\"e1\""));

        // Inserir `c` (100 bytes) ultrapassa 250 bytes -> despeja até <= 237 bytes (remove `b`).
        let evicted = cache
            .put("src", c, &[3; 100], None, 40, 250)
            .expect("put c");
        assert_eq!(evicted, 1);
        assert!(cache.get("src", b, 50).expect("get b").is_none());
        assert!(cache.get("src", a, 50).expect("get a2").is_some());
        assert!(cache.get("src", c, 50).expect("get c").is_some());
        assert_eq!(cache.stats().tile_count, 2);
        assert_eq!(cache.stats().total_bytes, 200);
    }

    #[test]
    fn persistencia_em_arquivo_e_limpeza() {
        let dir = std::env::temp_dir().join("rustmaps_test_cache");
        let _ = fs::remove_dir_all(&dir);
        let db_path = dir.join("cache.sqlite");

        let coord = TileCoord::new(3, 2, 4);
        {
            let mut cache = TileCache::open(&db_path).expect("abrir disco");
            cache
                .put(
                    "osm",
                    coord,
                    b"pngbytes",
                    Some("v1"),
                    100,
                    DEFAULT_MAX_CACHE_BYTES,
                )
                .expect("put");
        }

        let mut reopened = TileCache::open(&db_path).expect("reabrir");
        assert_eq!(reopened.stats().tile_count, 1);
        assert_eq!(reopened.stats().total_bytes, 8);
        let entry = reopened
            .get("osm", coord, 200)
            .expect("get")
            .expect("existe");
        assert_eq!(entry.data, b"pngbytes");

        reopened.clear_all().expect("clear");
        assert_eq!(reopened.stats().tile_count, 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
